package launch

import (
	"bytes"
	"cmp"
	"context"
	"errors"
	"fmt"
	"image"
	"io"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/sourcekind"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/sourceparse"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
)

func (c *directNativeConnection) panelViewLocked() *sessionpresentation.PanelView {
	p := c.panel
	if p == nil {
		return nil
	}
	cp := *p
	// Overview usage is a snapshot, but its directory follows Main even
	// when the panel stays open across a project switch.
	if p.Session && c.workspace != "" {
		cp.Workspace = c.workspace
		cp.Fields = append([]sessionpresentation.StatusField{{
			Group: "Session", Label: "Directory", Value: c.workspace, Path: true,
		}}, p.Fields...)
	} else {
		cp.Fields = slices.Clone(p.Fields)
	}
	cp.FeatureFields = slices.Clone(p.FeatureFields)
	return &cp
}

func (c *directNativeConnection) handleOpenDetails(ctx context.Context, req sessionapi.NativeDetailRequest) error {
	switch req.Kind {
	case sessionapi.NativeFileDetails:
		return c.openFileDetails(ctx, req)
	case sessionapi.NativeSkillDetails:
		return c.openSkillDetails(ctx, req)
	case sessionapi.NativeProcessDetails:
		return c.openProcessDetails(ctx, req)
	case sessionapi.NativeErrorDetails:
		c.mu.Lock()
		defer c.mu.Unlock()
		c.openErrorDetailsLocked(req)
		return nil
	case sessionapi.NativeRunDetails:
		return c.openEntryDetails(ctx, req, true)
	default:
		return c.openEntryDetails(ctx, req, false)
	}
}

func (c *directNativeConnection) openEntryDetails(ctx context.Context, req sessionapi.NativeDetailRequest, combinedRun bool) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	threadID := req.Displayed.ID
	if threadID == "" {
		if req.Agent && c.displayedThread != "" {
			threadID = c.displayedThread
		} else {
			threadID = c.mainThread
		}
	}
	sources := req.Sources
	var runRange *sessionpresentation.RunOutputRange
	if combinedRun && req.Path != "" {
		id, first, last, ok := commandRunTarget(req.Path)
		if !ok {
			return errors.New("the command run link is invalid")
		}
		rec := c.itemsByID[directItemKey{threadID, id}]
		if rec == nil || rec.itemType != "commandExecution" {
			return errors.New("the command run is unavailable in this thread")
		}
		sources = []uint64{rec.seq}
		if first > 0 {
			runRange = &sessionpresentation.RunOutputRange{First: first, Last: last}
		}
	}
	if len(sources) == 0 && req.Source != 0 {
		sources = []uint64{req.Source}
	}
	var records []*directItemRecord
	for _, seq := range sources {
		if rec := c.findRecordBySeqLocked(threadID, seq); rec != nil {
			records = append(records, rec)
		}
	}
	if len(records) == 0 && req.Path != "" {
		if rec := c.itemsByID[directItemKey{threadID, req.Path}]; rec != nil {
			records = append(records, rec)
		}
	}

	// A user can open Details between item completion and background receipt
	// delivery. Resolve just the selected items before publishing tab membership.
	var missing []nativeEditItem
	if !combinedRun && c.receiptPending != nil {
		for _, rec := range records {
			if !rec.entry.OutputComplete || rec.itemType != "commandExecution" && rec.itemType != "fileChange" {
				continue
			}
			key := nativeEditItem{threadID, rec.turnID, rec.id}
			if _, ok := c.editReceipts[key]; !ok {
				missing = append(missing, key)
			}
		}
	}
	var receiptErr error
	if len(missing) != 0 {
		c.mu.Unlock()
		receiptErr = c.loadReceipts(ctx, threadID, missing)
		c.mu.Lock()
	}
	var values []activity.Value
	for _, rec := range records {
		if len(missing) != 0 && rec.id != "" {
			current := c.itemsByID[directItemKey{threadID, rec.id}]
			if current == nil || current.turnID != rec.turnID {
				return errors.New("the detail target is no longer available")
			}
			rec = current
		}
		values = append(values, c.entryDetailValuesLocked(rec, combinedRun)...)
	}
	if receiptErr != nil {
		values = append(values, activity.Value{Content: activityfeed.Content{
			Kind: "op", Verb: "Captured edits unavailable", Body: receiptErr.Error(),
		}})
	}
	if len(values) == 0 {
		return errors.New("detail target not found")
	}
	pages := activity.DetailPages(values)
	if len(pages) == 0 {
		return errors.New("no detail pages available")
	}
	items := make([]sessionpresentation.DetailItem, 0, len(pages))
	selected := pages[0].ID
	var selectedRec *directItemRecord
	var selectedPage sessionpresentation.DetailItem
	for i, page := range pages {
		page.CombinedOutput = combinedRun || page.BatchExit
		rec := c.findRecordBySeqLocked(threadID, page.Source)
		// Code Mode records successful fs.readFile calls as path-only receipts.
		// Ordinary reads with retained output keep their historical bytes.
		localRead := !combinedRun && page.Verb == "Read" && page.Output == 0 && rec != nil &&
			strings.HasPrefix(rec.id, "code-mode-read:")
		page.Targets = c.resolveCommandTargetsLocked(page.Value, localRead)
		var outVer uint64
		retained := false
		outputLive := false
		if rec != nil {
			outVer = rec.entry.Revision
			if page.AttachmentID != "" {
				page.Output = page.Operation
				page.Tail = []string{"Loading attachment…"}
				retained = true
			} else if page.Output != 0 && rec.output != "" || len(page.Tail) > 0 {
				retained = true
			}
			outputLive = rec.entry.Running && page.Approval != "Pending Approval"
		}
		item := sessionpresentation.DetailItem{
			DetailPage:    page,
			OutputVersion: outVer,
			Retained:      retained,
			PatchPending:  page.CaptureID != "" && page.Code == "",
			OutputLive:    outputLive,
		}
		if localRead && len(page.Targets) > 0 {
			for j, target := range page.Targets {
				file := item
				if j > 0 {
					file.ID += "/read" + strconv.Itoa(j+1)
				}
				file.LocalRead = true
				file.Path, file.SyntaxPath = target.Label, target.Path
				file.Code, file.DetailCode = "", ""
				file.Reads = []activityfeed.Read{{Path: target.Label}}
				file.Targets = nil
				if target.SavedDiff {
					target.Preview = false
					file.Targets = []activity.DetailTargetAction{target}
				}
				items = append(items, file)
				if (i == 0 || page.Source == req.Source) && j == 0 ||
					page.Source == req.Source && req.ReadPath == target.Label {
					// Keep the explicitly selected file when a receipt has multiple tabs.
					selected, selectedRec, selectedPage = file.ID, rec, file
				}
			}
			continue
		}
		items = append(items, item)
		if i == 0 ||
			(req.Source == 0 || page.Source == req.Source) &&
				(req.Operation != 0 && page.Operation == req.Operation || req.Output != 0 && page.Output == req.Output) ||
			(req.Path != "" && (page.Path == req.Path || page.Label == req.Path)) {
			selected = page.ID
			selectedRec = rec
			selectedPage = item
		}
	}
	for i := range items {
		if !items[i].BatchExit || len(items[i].Targets) > 0 {
			continue
		}
		var combined []activity.DetailTargetAction
		for _, peer := range items {
			if peer.Source == items[i].Source && !peer.BatchExit && len(peer.Targets) > 0 {
				combined = mergeDetailTargetActions(combined, peer.Targets)
			}
		}
		items[i].Targets = combined
		if items[i].ID == selected {
			selectedPage = items[i]
		}
	}
	if selectedRec != nil && selectedRec.itemType == "commandExecution" && !selectedPage.Effect {
		for _, item := range items {
			if item.Source == selectedRec.seq && item.BatchExit {
				selected, selectedPage = item.ID, item
				break
			}
		}
	}
	c.detailSeq++
	id := sessionpresentation.DetailID{Attachment: c.attachID, Selection: c.detailSeq}
	caller := c.threadCallers[threadID]
	if caller == "" {
		caller = "/root"
	}
	details := &sessionapi.NativeDetails{
		Source:   sessionpresentation.Thread{ID: threadID, Caller: caller},
		Selected: selected,
		Agent:    req.Agent,
		RunRange: runRange,
		View: sessionpresentation.DetailView{
			Revision: c.detailSeq,
			ID:       id,
			Pages:    items,
		},
	}
	if selectedPage.Output > 0 {
		c.setDetailsOutputLocked(details, selectedPage.ID, selectedPage.OutputVersion, selectedRec, selectedPage.DetailPage)
	}
	c.details = details
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) entryDetailValuesLocked(rec *directItemRecord, combinedRun bool) []activity.Value {
	if rec.itemType == "userMessage" && rec.spilledText != "" {
		return []activity.Value{{
			Source: rec.seq,
			Content: activityfeed.Content{
				Kind:  "user",
				Verb:  "Your message",
				Label: rec.spilledMeta,
				Body:  rec.spilledText,
			},
		}}
	}
	values := activity.CloneValues(rec.entry.Values)
	if combinedRun && len(values) > 1 && values[len(values)-1].BatchExit {
		values = values[len(values)-1:]
	}
	if !combinedRun && (rec.itemType == "commandExecution" || rec.itemType == "fileChange") {
		if edits := c.capturedDetailValuesLocked(rec); len(edits) > 0 {
			if rec.itemType == "fileChange" {
				for _, edit := range edits {
					matched := false
					for i := range values {
						path := values[i].Path
						if !filepath.IsAbs(path) {
							path = filepath.Join(edit.Workdir, path)
						}
						if path == edit.Path {
							edit.Operation = values[i].Operation
							values[i] = edit
							matched = true
							break
						}
					}
					if !matched {
						values = append(values, edit)
					}
				}
			} else {
				values = append(values, edits...)
			}
			activity.Identify(values, rec.seq)
		}
	}
	if label := c.detailApprovalLabelLocked(rec); label != "" {
		c.applyDetailApproval(rec, values, label)
	}
	return values
}

func (c *directNativeConnection) detailApprovalLabelLocked(rec *directItemRecord) string {
	key := directApprovalItemKey{rec.threadID, rec.turnID, rec.id}
	for _, req := range c.requests {
		if req.approval != nil && req.approvalItemKey() == key {
			return "Pending Approval"
		}
	}
	return c.itemApprovals[key]
}

func applyDirectActivityApproval(value *activity.Value, label string) {
	value.Approval = label
	if label == "Pending Approval" {
		value.Running = false
	}
}

// Captured changes can appear after the invocation result; leave them independent.
func (c *directNativeConnection) applyDetailApproval(rec *directItemRecord, values []activity.Value, label string) {
	for i := range values {
		if rec.itemType == "fileChange" ||
			(rec.itemType == "commandExecution" && len(rec.entry.Values) != 0 &&
				values[i].Operation == rec.entry.Values[len(rec.entry.Values)-1].Operation) {
			applyDirectActivityApproval(&values[i], label)
		}
	}
}

func (c *directNativeConnection) refreshApprovalDetailsLocked(rec *directItemRecord) {
	if c.details == nil || c.details.View.Processes || len(rec.entry.Values) == 0 ||
		(rec.itemType != "commandExecution" && rec.itemType != "fileChange") {
		return
	}
	label := c.detailApprovalLabelLocked(rec)
	details := *c.details
	for i, page := range details.View.Pages {
		if page.Source != rec.seq {
			continue
		}
		outcome := label
		if outcome == "" && rec.itemType == "commandExecution" && rec.entry.Outcome == "declined" {
			outcome = "Denied"
		}
		outputLive := rec.entry.Running && outcome != "Pending Approval"
		if (rec.itemType == "fileChange" || page.Operation == rec.entry.Values[len(rec.entry.Values)-1].Operation) &&
			(page.Approval != outcome || page.OutputLive != outputLive) {
			if details.View.Revision == c.details.View.Revision {
				details.View.Pages = slices.Clone(details.View.Pages)
				details.View.Revision++
			}
			page.Running = rec.entry.Running
			applyDirectActivityApproval(&page.Value, outcome)
			page.OutputLive = outputLive
			details.View.Pages[i] = page
		}
	}
	c.details = &details
}

func (c *directNativeConnection) openFileDetails(ctx context.Context, req sessionapi.NativeDetailRequest) error {
	c.mu.Lock()
	threadID := cmp.Or(req.Displayed.ID, c.mainThread)
	workspace := c.workspaceForThreadLocked(threadID)
	caller := cmp.Or(c.threadCallers[threadID], "/root")
	attachment := c.attachID
	c.mu.Unlock()

	sel, ok := markdownFileTarget(workspace, req.Path)
	if !ok {
		return fmt.Errorf("invalid file path: %s", req.Path)
	}
	sel, _, err := sel.stat()
	var source string
	var raster bool
	if err == nil {
		source, raster, err = readDetailFile(ctx, sel.path)
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	displayPath := pathdisplay.ForWorkspace(workspace, sel.path)
	file := &activity.DetailFile{Path: displayPath, AbsPath: sel.path, Source: source, First: sel.first, Last: sel.last}
	path := displayPath + sel.location
	value := activity.Value{Kind: "reads", Verb: "Read", Path: path, SyntaxPath: sel.path,
		Reads: []activityfeed.Read{{Path: path}},
	}
	var pages []activity.Value
	switch {
	case err != nil:
		value.Kind, value.Verb, value.Body = "error", "", err.Error()
	case raster:
		value.Verb, file.ImagePath = "View", sel.path
	default:
		content := textsanitize.Safe(source, false)
		value.Tail = strings.Split(content, "\n")
		if format, _ := sourcekind.Classify(sel.path); format.Kind == "markdown" {
			rendered := value
			rendered.Body, rendered.Tail, rendered.DetailLines = content, nil, len(value.Tail)
			pages = append(pages, rendered)
		}
	}
	pages = append(pages, value)
	items := make([]sessionpresentation.DetailItem, 0, len(pages))
	for _, page := range activity.DetailPages(pages) {
		items = append(items, sessionpresentation.DetailItem{DetailPage: page})
	}
	selected := items[0].ID
	if file.First > 0 {
		selected = items[len(items)-1].ID
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.attachID != attachment {
		return sessionpresentation.ErrStaleIntent
	}
	file.SavedDiff = c.hasSavedDiffPathLocked(sel.path)
	c.detailSeq++
	id := sessionpresentation.DetailID{Attachment: c.attachID, Selection: c.detailSeq}
	c.details = &sessionapi.NativeDetails{
		Source:   sessionpresentation.Thread{ID: threadID, Caller: caller},
		Selected: selected,
		Agent:    req.Agent,
		File:     file,
		View: sessionpresentation.DetailView{
			Revision: c.detailSeq,
			ID:       id,
			Pages:    items,
		},
	}
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) hasSavedDiffPathLocked(absPath string) bool {
	if c.review == nil || c.review.Failure != "" || absPath == "" {
		return false
	}
	clean := filepath.Clean(absPath)
	ws := cmp.Or(c.review.Workspace, c.workspace)
	rel := pathdisplay.ForWorkspace(ws, clean)
	diffPub := c.review.Publication.ForDiff(c.review.Workspace)
	for _, file := range diffPub.Files {
		visible := file
		if v, ok := diffPub.Unfiltered[file.Key()]; ok {
			visible = v
		}
		if len(visible.Chunks) == 0 {
			continue
		}
		fileClean := filepath.Clean(file.Path)
		if fileClean == clean || pathdisplay.ForWorkspace(ws, fileClean) == rel {
			return true
		}
	}
	return false
}

func (c *directNativeConnection) resolveCommandTargetsLocked(val activity.Value, localRead bool) []activity.DetailTargetAction {
	if val.Verb == "Skill" {
		return nil
	}
	baseDir := c.workspace
	if val.Workdir != "" {
		if filepath.IsAbs(val.Workdir) {
			baseDir = val.Workdir
		} else if baseDir != "" {
			baseDir = filepath.Join(baseDir, val.Workdir)
		}
	}
	var actions []activity.DetailTargetAction
	add := func(rawPath string, rawRanges []string) {
		if rawPath == "" || rawPath == "-" || strings.ContainsAny(rawPath, "\x00\r\n\x1b") {
			return
		}
		if rawPath == "." || rawPath == ".." || strings.HasSuffix(rawPath, "/") || strings.HasSuffix(rawPath, "/.") || strings.HasSuffix(rawPath, "/..") {
			return
		}
		resolved := rawPath
		if !filepath.IsAbs(resolved) {
			if !filepath.IsAbs(baseDir) {
				return
			}
			resolved = filepath.Join(baseDir, resolved)
		}
		resolved = filepath.Clean(resolved)
		savedDiff := c.hasSavedDiffPathLocked(resolved)
		var preview bool
		if !localRead {
			info, err := os.Stat(resolved)
			preview = err == nil && info.Mode().IsRegular()
			if !preview && !savedDiff {
				return
			}
		}
		var ranges []string
		for _, r := range rawRanges {
			if _, _, ok := activity.ParseCommandRange(r); ok && !slices.Contains(ranges, r) {
				ranges = append(ranges, r)
			}
		}
		label := rawPath
		if !localRead {
			label = pathdisplay.ForWorkspace(c.workspace, resolved)
		}
		actions = mergeDetailTargetActions(actions, []activity.DetailTargetAction{{
			Label:     label,
			Path:      resolved,
			Ranges:    ranges,
			Preview:   preview,
			SavedDiff: savedDiff,
		}})
	}
	for _, read := range val.Reads {
		if read.NonFile {
			continue
		}
		add(read.Path, read.Ranges)
	}
	for _, target := range val.SearchTargets {
		add(target, nil)
	}
	return actions
}

func mergeDetailTargetActions(dst, src []activity.DetailTargetAction) []activity.DetailTargetAction {
	for _, incoming := range src {
		idx := slices.IndexFunc(dst, func(existing activity.DetailTargetAction) bool {
			return existing.Path == incoming.Path
		})
		if idx < 0 {
			cp := incoming
			cp.Ranges = slices.Clone(incoming.Ranges)
			dst = append(dst, cp)
			continue
		}
		dst[idx].Preview = dst[idx].Preview || incoming.Preview
		dst[idx].SavedDiff = dst[idx].SavedDiff || incoming.SavedDiff
		for _, r := range incoming.Ranges {
			if !slices.Contains(dst[idx].Ranges, r) {
				dst[idx].Ranges = append(dst[idx].Ranges, r)
			}
		}
	}
	return dst
}

// Source: mekugi-tui/apps/mekugi/internal/launch/markdown_file_dialog.go:283:335@[cc041cd0] readMarkdownFile
func readDetailFile(ctx context.Context, path string) (string, bool, error) {
	const limit = 8 << 20
	file, err := sourceparse.Open(path)
	if err != nil {
		return "", false, err
	}
	defer file.Close()
	stop := context.AfterFunc(ctx, func() { _ = file.Close() })
	defer stop()
	info, err := file.Stat()
	if err != nil {
		return "", false, err
	}
	if !info.Mode().IsRegular() {
		return "", false, errors.New("not a regular file")
	}
	data, err := io.ReadAll(io.LimitReader(file, limit+1))
	if err != nil {
		return "", false, err
	}
	if len(data) <= limit && utf8.Valid(data) && bytes.IndexByte(data, 0) < 0 {
		return string(data), false, nil
	}
	reader := io.MultiReader(bytes.NewReader(data), io.LimitReader(file, terminalui.ImageInputLimit-int64(len(data))))
	_, format, err := image.DecodeConfig(reader)
	if format != "" {
		if err != nil {
			return "", false, fmt.Errorf("image preview unavailable: %w", err)
		}
		if info.Size() > terminalui.ImageInputLimit {
			return "", false, fmt.Errorf("image exceeds %d-byte preview limit", terminalui.ImageInputLimit)
		}
		return "", true, nil
	}
	if len(data) > limit {
		return "", false, fmt.Errorf("file exceeds %d-byte dialog limit", limit)
	}
	return "", false, errors.New("file is not UTF-8 text")
}

func (c *directNativeConnection) openSkillDetails(ctx context.Context, req sessionapi.NativeDetailRequest) error {
	c.mu.Lock()
	threadID := cmp.Or(req.Displayed.ID, c.displayedThread, c.mainThread)
	cwd := c.workspaceForThreadLocked(threadID)
	caller := cmp.Or(c.threadCallers[threadID], req.Displayed.Caller, "/root")
	names := c.loadedSkillsLocked(threadID)
	c.mu.Unlock()

	var b strings.Builder
	if len(names) == 0 {
		b.WriteString("No skills loaded.")
	} else {
		skills := c.loadSkills(ctx, cwd)
		for _, name := range names {
			fmt.Fprintf(&b, "- **%s**", name)
			index := slices.IndexFunc(skills, func(skill completion.Choice) bool { return skill.Name == name })
			if index < 0 {
				b.WriteByte('\n')
				continue
			}
			sk := skills[index]
			if sk.Description != "" {
				fmt.Fprintf(&b, " — %s", sk.Description)
			}
			if sk.Path != "" {
				fmt.Fprintf(&b, " (`%s`)", sk.Path)
			}
			b.WriteByte('\n')
		}
	}
	page := activity.DetailPage{
		ID: "skills",
		Value: activity.Value{
			Content: activityfeed.Content{
				Kind: "text",
				Verb: "Skills",
				Body: strings.TrimSpace(b.String()),
			},
		},
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	c.detailSeq++
	id := sessionpresentation.DetailID{Attachment: c.attachID, Selection: c.detailSeq}
	c.details = &sessionapi.NativeDetails{
		Source:   sessionpresentation.Thread{ID: threadID, Caller: caller},
		Selected: page.ID,
		Agent:    req.Agent,
		View: sessionpresentation.DetailView{
			Revision: c.detailSeq,
			ID:       id,
			Pages:    []sessionpresentation.DetailItem{{DetailPage: page}},
		},
	}
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) openErrorDetailsLocked(req sessionapi.NativeDetailRequest) {
	threadID := cmp.Or(req.Displayed.ID, c.displayedThread, c.mainThread)
	var values []activity.Value
	for _, rec := range c.items[threadID] {
		if rec.entry.Kind == "error" && !rec.entry.Hidden() && (req.Source == 0 || req.Source == rec.seq) {
			values = append(values, rec.entry.Values...)
		}
	}
	c.publishErrorDetailsLocked(threadID, req.Agent, values)
}

func (c *directNativeConnection) publishErrorDetailsLocked(threadID string, agent bool, values []activity.Value) {
	pages := activity.DetailPages(values)
	if len(pages) == 0 {
		return
	}
	items := make([]sessionpresentation.DetailItem, 0, len(pages))
	for _, p := range pages {
		items = append(items, sessionpresentation.DetailItem{DetailPage: p})
	}
	c.detailSeq++
	id := sessionpresentation.DetailID{Attachment: c.attachID, Selection: c.detailSeq}
	caller := cmp.Or(c.threadCallers[threadID], "/root")
	c.details = &sessionapi.NativeDetails{
		Source:   sessionpresentation.Thread{ID: threadID, Caller: caller},
		Selected: items[len(items)-1].ID,
		Agent:    agent,
		View: sessionpresentation.DetailView{
			Revision: c.detailSeq,
			ID:       id,
			Pages:    items,
		},
	}
	c.publishLocked()
}

func sameCommandTargetInputs(a, b activity.Value) bool {
	return a.Kind == b.Kind &&
		a.Workdir == b.Workdir &&
		slices.Equal(a.SearchTargets, b.SearchTargets) &&
		slices.EqualFunc(a.Reads, b.Reads, func(x, y activityfeed.Read) bool {
			return x.Path == y.Path && x.NonFile == y.NonFile && slices.Equal(x.Ranges, y.Ranges)
		})
}

// Follow the command, not its enclosing item's or turn's completion event.
func (c *directNativeConnection) refreshCommandDetailsLocked(rec *directItemRecord) {
	if c.details == nil || c.details.View.Processes || len(rec.entry.Values) == 0 {
		return
	}
	result := rec.entry.Values[len(rec.entry.Values)-1]
	if label := c.detailApprovalLabelLocked(rec); label != "" {
		applyDirectActivityApproval(&result, label)
	}
	details := *c.details
	for i, page := range details.View.Pages {
		if page.LocalRead || page.Source != rec.seq || page.Operation != result.Operation {
			continue
		}
		details.View.Pages = slices.Clone(details.View.Pages)
		prev := page.Value
		page.Value = result
		if !sameCommandTargetInputs(prev, result) {
			page.Targets = c.resolveCommandTargetsLocked(result, false)
		}
		page.OutputVersion = rec.entry.Revision
		page.Retained = rec.output != ""
		page.OutputLive = rec.entry.Running && result.Approval != "Pending Approval"
		details.View.Pages[i] = page
		if page.Output > 0 && (details.Selected == page.ID ||
			details.Output != nil && details.Output.Page == page.ID) {
			c.setDetailsOutputLocked(&details, page.ID, page.OutputVersion, rec, page.DetailPage)
		}
		details.View.Revision++
		c.details = &details
		return
	}
}

func (c *directNativeConnection) setDetailsOutputLocked(details *sessionapi.NativeDetails, pageID string, version uint64, rec *directItemRecord, page activity.DetailPage) {
	details.Output = c.buildDetailOutputLocked(details.View.ID, pageID, version, rec, page)
	if details.RunRange == nil {
		return
	}
	selected := *details.RunRange
	lines := details.Output.View.Lines
	limit := len(lines)
	for i, line := range lines {
		if count, ok := strings.CutPrefix(line, "... "); ok && strings.HasSuffix(count, " bytes omitted ...") {
			// The prefix's last line may have been clipped mid-line.
			limit = max(0, i-1)
			break
		}
	}
	selected.Available = selected.Last <= limit
	details.RunRange = &selected
}

func (c *directNativeConnection) buildDetailOutputLocked(id sessionpresentation.DetailID, pageID string, version uint64, rec *directItemRecord, page activity.DetailPage) *sessionpresentation.DetailOutput {
	var lines []string
	var inlineImage string
	done := !page.Running
	if page.AttachmentID != "" {
		lines = []string{"Attachment content unavailable."}
		if rec != nil {
			if source, ok := rec.sourceDetails[page.AttachmentID]; ok {
				lines = strings.Split(textsanitize.Safe(source.text, false), "\n")
				inlineImage = source.image
			}
		}
	} else if rec != nil {
		lines = directOutputLines(rec.output)
	}
	if len(lines) == 0 && len(page.Tail) > 0 {
		lines = slices.Clone(page.Tail)
	}
	return &sessionpresentation.DetailOutput{
		InlineImage: inlineImage,
		DetailOutputRequest: sessionpresentation.DetailOutputRequest{
			ID:      id,
			Page:    pageID,
			Version: version,
		},
		View: activityfeed.OutputView{
			Lines:  lines,
			Done:   done,
			Exited: page.Exited,
			Exit:   page.ExitCode,
		},
	}
}

func (c *directNativeConnection) handleDetailOutput(ctx context.Context, req sessionpresentation.DetailOutputRequest) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.details == nil || c.details.View.ID != req.ID {
		return
	}
	for index, p := range c.details.View.Pages {
		if p.ID != req.Page || p.OutputVersion != req.Version {
			continue
		}
		if p.LocalRead {
			c.mu.Unlock()
			source, raster, err := readDetailFile(ctx, p.SyntaxPath)
			c.mu.Lock()
			if ctx.Err() != nil || c.details == nil || c.details.View.ID != req.ID {
				return
			}
			output := &sessionpresentation.DetailOutput{
				DetailOutputRequest: req,
				View:                activityfeed.OutputView{Done: true},
			}
			switch {
			case err != nil:
				output.Notice = "Current file unavailable: " + err.Error()
			case raster:
				output.Notice = "Current file is not text."
			default:
				output.View.Lines = strings.Split(textsanitize.Safe(source, false), "\n")
			}
			details := *c.details
			details.Output = output
			c.details = &details
			c.publishLocked()
			return
		}
		var rec *directItemRecord
		if p.Process != nil {
			rec = c.processRecordLocked(*p.Process)
		} else {
			rec = c.findRecordBySeqLocked(c.details.Source.ID, p.Source)
		}
		if p.PatchPending {
			var code string
			var err error
			if rec == nil {
				err = errors.New("command is no longer available in the transcript")
			} else {
				key := nativeEditItem{rec.threadID, rec.turnID, rec.id}
				c.mu.Unlock()
				code, err = c.readDetailPatch(ctx, key, p.CaptureID, p.Path)
				c.mu.Lock()
			}
			if c.details == nil || c.details.View.ID != req.ID || index >= len(c.details.View.Pages) || c.details.View.Pages[index].ID != p.ID {
				return
			}
			details := *c.details
			details.View.Pages = slices.Clone(details.View.Pages)
			// Keep only the displayed patch. Revisiting a different tab can
			// never accumulate the full operation's patches in memory.
			for i := range details.View.Pages {
				page := &details.View.Pages[i]
				if page.CaptureID != "" && page.Code != "" && i != index {
					page.Code = ""
					page.PatchPending = true
					page.Revision++
				}
			}
			page := &details.View.Pages[index]
			page.PatchPending = false
			page.Code = code
			if errors.Is(err, errChangePatchLimit) {
				page.Body += "\nPatch not displayed: " + err.Error()
			} else if err != nil {
				page.Body += "\nPatch unavailable: " + err.Error()
			}
			page.Revision++
			details.View.Revision++
			c.details = &details
			c.publishLocked()
			return
		}
		details := *c.details
		c.setDetailsOutputLocked(&details, req.Page, req.Version, rec, p.DetailPage)
		c.details = &details
		c.publishLocked()
		return
	}
}

type directStatusAccount struct {
	Type  string `json:"type"`
	Email string `json:"email"`
	Plan  string `json:"planType"`
}

type directAccountReadResponse struct {
	Account            *directStatusAccount `json:"account"`
	RequiresOpenaiAuth *bool                `json:"requiresOpenaiAuth"`
}

func (c *directNativeConnection) openStatusPanel(ctx context.Context) error {
	c.mu.Lock()
	c.panelSeq++
	panelID := c.panelSeq
	c.panelKind = "status"
	c.panel = &sessionpresentation.PanelView{
		ID:        panelID,
		Fields:    c.buildStatusFieldsLocked(),
		Workspace: c.workspace,
	}
	shouldRefresh := c.wire != nil && (!c.cachedAccountReady || c.cachedRequiresOpenaiAuth || c.cachedAccountErr != "")
	c.publishLocked()
	c.mu.Unlock()

	if shouldRefresh {
		go c.refreshStatusPanel(c.ctx, panelID)
	}
	return nil
}

func (c *directNativeConnection) refreshStatusPanel(ctx context.Context, panelID uint64) {
	if c.wire == nil {
		return
	}
	c.mu.Lock()
	threadID := c.mainThread
	c.mu.Unlock()
	params := struct {
		RefreshToken bool   `json:"refreshToken"`
		ThreadID     string `json:"threadId,omitempty"`
	}{
		RefreshToken: false,
		ThreadID:     threadID,
	}
	var accountResp directAccountReadResponse
	accountErr := c.wire.Call(ctx, "account/read", params, &accountResp)

	c.mu.Lock()
	if c.mainThread != threadID {
		c.mu.Unlock()
		return
	}
	c.cachedAccountReady = true
	requiresOpenaiAuth := false
	if accountErr == nil {
		if accountResp.RequiresOpenaiAuth != nil {
			requiresOpenaiAuth = *accountResp.RequiresOpenaiAuth
		} else {
			requiresOpenaiAuth = accountResp.Account != nil
		}
		c.cachedRequiresOpenaiAuth = requiresOpenaiAuth
		if requiresOpenaiAuth && accountResp.Account != nil {
			cp := *accountResp.Account
			c.cachedAccount = &cp
		} else {
			c.cachedAccount = nil
		}
		if !requiresOpenaiAuth {
			c.cachedRateLimits = nil
			c.cachedLimitsErr = ""
		}
		c.cachedAccountErr = ""
	} else {
		c.cachedAccountErr = "account/read: " + accountErr.Error()
	}
	shouldRefreshLimits := accountErr == nil && requiresOpenaiAuth && accountResp.Account != nil && accountResp.Account.Type == "chatgpt"
	c.updateOpenStatusPanelLocked(panelID)
	c.mu.Unlock()

	if !shouldRefreshLimits {
		return
	}
	if err := c.refreshRateLimits(ctx, threadID); err != nil {
		c.mu.Lock()
		if c.mainThread == threadID {
			c.cachedLimitsErr = err.Error()
			c.updateOpenStatusPanelLocked(panelID)
		}
		c.mu.Unlock()
	}
}

func (c *directNativeConnection) updateOpenStatusPanelLocked(panelID uint64) {
	if c.panel == nil || c.panelKind != "status" || c.panel.ID != panelID {
		return
	}
	c.panel.Fields = c.buildStatusFieldsLocked()
	c.panel.Workspace = c.workspace
	c.publishLocked()
}

func (c *directNativeConnection) buildStatusFieldsLocked() []sessionpresentation.StatusField {
	var fields []sessionpresentation.StatusField
	add := func(group, label, value string) {
		if value != "" {
			fields = append(fields, sessionpresentation.StatusField{Group: group, Label: label, Value: value})
		}
	}
	add("Model", "Model", c.model)
	add("Model", "Reasoning", c.effort)
	add("Model", "Service tier", c.tier)
	add("Model", "Model provider", c.modelProvider)
	add("Session", "Directory", c.workspace)
	add("Session", "Thread", c.mainThread)
	if c.title != "" {
		add("Session", "Title", c.title)
	}
	add("Session", "Agents.md", strings.Join(c.instructionSources, ", "))
	add("Permissions", "Approvals", approvalModeSummary(c.approvalPolicy, c.approvalsReviewer))
	if u, ok := c.threadUsage[c.mainThread]; ok {
		if u.InputTokens > 0 || u.OutputTokens > 0 {
			add("Usage", "Token usage", fmt.Sprintf("%s input · %s output", activityui.FormatUsageTokens(u.InputTokens), activityui.FormatUsageTokens(u.OutputTokens)))
		}
		if u.CostKnown {
			prefix := "$"
			if u.CostPartial {
				prefix = "≥$"
			}
			add("Usage", "Estimated cost", fmt.Sprintf("%s%.2f", prefix, u.EstimatedCostUSD))
		}
		if label := u.throughputLabel(); label != "" {
			add("Usage", "Output speed", label)
		}
		if u.ContextWindow > 0 {
			remaining := 100 * (1 - min(1, float64(u.ContextTokens)/float64(u.ContextWindow)))
			fields = append(fields, sessionpresentation.StatusField{
				Group:     "Usage",
				Label:     "Context window",
				Value:     fmt.Sprintf("%.0f%% left", remaining),
				Detail:    fmt.Sprintf("%s used / %s", activityui.FormatUsageTokens(u.ContextTokens), activityui.FormatUsageTokens(u.ContextWindow)),
				Remaining: &remaining,
			})
		}
	}
	if c.cachedAccount != nil {
		switch c.cachedAccount.Type {
		case "chatgpt":
			add("Account", "Sign-in", "ChatGPT")
			add("Account", "Email", c.cachedAccount.Email)
			if c.cachedAccount.Plan != "" && c.cachedAccount.Plan != "unknown" {
				add("Account", "Plan", c.cachedAccount.Plan)
			}
			add("Account", "Usage details", "https://chatgpt.com/codex/settings/usage")
		case "apiKey":
			add("Account", "Sign-in", "API key")
		}
	} else if !c.cachedAccountReady {
		fields = append(fields, sessionpresentation.StatusField{Group: "Account", Value: "Loading account…"})
	} else if c.cachedAccountErr != "" {
		fields = append(fields, sessionpresentation.StatusField{Group: "Account", Value: c.cachedAccountErr, Alert: true})
	}
	if c.cachedRateLimits != nil {
		fields = append(fields, c.cachedRateLimits.statusFields()...)
	} else if c.mainThread != "" && c.cachedAccount != nil && c.cachedAccount.Type == "chatgpt" {
		if c.cachedLimitsErr != "" {
			fields = append(fields, sessionpresentation.StatusField{Group: "Usage", Label: "Usage limits", Value: c.cachedLimitsErr, Alert: true})
		} else {
			fields = append(fields, sessionpresentation.StatusField{Group: "Usage", Value: "Loading usage limits…"})
		}
	}
	return fields
}

func (limits directRateLimitsResponse) statusFields() []sessionpresentation.StatusField {
	buckets := limits.ByID
	if len(buckets) == 0 {
		buckets = map[string]directRateLimitSnapshot{"Usage": limits.RateLimits}
	}
	const dateLayout = "Jan 2 15:04 UTC-07:00"
	var fields []sessionpresentation.StatusField
	for _, id := range slices.Sorted(maps.Keys(buckets)) {
		bucket := buckets[id]
		name := cmp.Or(bucket.Name, id)
		for position, window := range []*directRateLimitWindow{bucket.Primary, bucket.Secondary} {
			if window == nil {
				continue
			}
			remaining := max(0, min(100, 100-window.Used))
			field := sessionpresentation.StatusField{
				Group: "Usage", Label: name + " " + window.label(position) + " limit",
				Value: fmt.Sprintf("%.0f%% left", remaining), Remaining: &remaining,
			}
			if window.Resets != nil {
				field.Detail = "resets " + time.Unix(*window.Resets, 0).Local().Format(dateLayout)
			}
			fields = append(fields, field)
		}
		if bucket.Credits != nil {
			var value string
			if bucket.Credits.Unlimited {
				value = "unlimited"
			} else if bucket.Credits.Balance != nil {
				value = *bucket.Credits.Balance
			}
			if value != "" {
				fields = append(fields, sessionpresentation.StatusField{Group: "Usage", Label: name + " credits", Value: value})
			}
		}
	}
	if resets := limits.Resets; resets != nil {
		const group = "Usage limit resets"
		fields = append(fields, sessionpresentation.StatusField{Group: group, Label: "Available", Value: fmt.Sprint(resets.Available)})
		for _, credit := range resets.Credits {
			if credit.Status != "available" {
				continue
			}
			label := credit.Title
			if label == "" && credit.Type == "codexRateLimits" {
				label = "Full reset"
			}
			value := "Does not expire"
			if credit.Expires != nil {
				value = "Expires " + time.Unix(*credit.Expires, 0).Local().Format(dateLayout)
			}
			fields = append(fields, sessionpresentation.StatusField{Group: group, Label: cmp.Or(label, "Reset"), Value: value})
		}
	}
	return fields
}

func (c *directNativeConnection) ReadFeatureUse(ctx context.Context, threads []string) (map[string]observation.FeatureUse, error) {
	var response struct {
		Threads map[string]observation.FeatureUse `json:"threads"`
	}
	err := c.wire.Call(ctx, "featureUse/read", map[string]any{"threads": threads}, &response)
	return response.Threads, err
}

func (c *directNativeConnection) readFeatureFields(ctx context.Context, thread, name string) []sessionpresentation.StatusField {
	var response struct {
		Data []directWireThread `json:"data"`
	}
	err := c.wire.Call(ctx, "thread/subtree/list", map[string]string{"threadId": thread}, &response)
	if err != nil {
		return sessionpresentation.FeatureFields(name, sessionpresentation.FeatureSnapshot{Err: err})
	}
	var descendants []string
	for _, entry := range response.Data {
		if entry.ID != thread {
			descendants = append(descendants, entry.ID)
		}
	}
	return sessionpresentation.FeatureFields(name, sessionpresentation.ReadNativeFeatureUse(ctx, thread, descendants, c))
}

func (c *directNativeConnection) openSessionPanel(ctx context.Context) error {
	var diagnostics struct {
		DebugPath        string  `json:"debugPath"`
		ProviderRequests *uint64 `json:"providerRequests"`
	}
	diagnosticsErr := c.wire.Call(ctx, "server/diagnostics", struct{}{}, &diagnostics)
	c.mu.Lock()
	defer c.mu.Unlock()
	var fields []sessionpresentation.StatusField
	add := func(group, label, value string) {
		if value != "" {
			fields = append(fields, sessionpresentation.StatusField{Group: group, Label: label, Value: value})
		}
	}
	add("Session", "Thread", c.mainThread)
	add("Session", "Model", c.model)
	if diagnosticsErr == nil {
		add("This launch", "Debug path", diagnostics.DebugPath)
		if diagnostics.ProviderRequests != nil {
			add("This launch", "Provider requests", fmt.Sprint(*diagnostics.ProviderRequests))
		}
	}
	var totalIn, totalCached, totalOut, totalReasoning, turns, totalRoundtrips uint64
	var totalCost float64
	usageKnown, costKnown, costPartial := false, false, false
	usagePartial, roundtripsPartial := false, false
	for _, row := range c.rosterLocked() {
		a := row.Agent
		totalIn += a.InputTokens
		totalOut += a.OutputTokens
		turns += a.Turns
		totalRoundtrips += a.Roundtrips
		roundtripsPartial = roundtripsPartial || a.RoundtripsPartial
		usagePartial = usagePartial || a.UsagePartial
		if usage, ok := c.threadUsage[a.Thread]; ok && usage.TokensKnown {
			usageKnown = true
			totalCached += usage.CachedInputTokens
			totalReasoning += usage.ReasoningOutputTokens
		}
		if a.CostKnown {
			totalCost += a.Cost
			costKnown = true
		}
		costPartial = costPartial || a.CostPartial || (a.Roundtrips > 0 && !a.CostKnown)
	}
	if usageKnown {
		prefix := ""
		if usagePartial {
			prefix = "≥"
		}
		add("Usage", "Input tokens", prefix+activityui.FormatUsageTokens(totalIn))
		add("Usage", "Cached input tokens", prefix+activityui.FormatUsageTokens(totalCached))
		if totalCached <= totalIn {
			add("Usage", "Uncached input tokens", prefix+activityui.FormatUsageTokens(totalIn-totalCached))
		}
		add("Usage", "Output tokens", prefix+activityui.FormatUsageTokens(totalOut))
		add("Usage", "Reasoning tokens", prefix+activityui.FormatUsageTokens(totalReasoning))
	}
	if costKnown {
		prefix := "$"
		if costPartial {
			prefix = "≥$"
		}
		add("Usage", "Total cost", fmt.Sprintf("%s%.2f", prefix, totalCost))
	}
	if turns > 0 {
		add("Usage", "Turns", fmt.Sprintf("%d", turns))
	}
	if totalRoundtrips > 0 {
		prefix := ""
		if roundtripsPartial {
			prefix = "≥"
		}
		add("Usage", "Roundtrips", fmt.Sprintf("%s%d", prefix, totalRoundtrips))
	}
	if u, ok := c.threadUsage[c.mainThread]; ok {
		if label := u.throughputLabel(); label != "" {
			add("Usage", "Average output", label)
		}
		if u.WorkDurationMs > 0 {
			add("Usage", "Work duration", (time.Duration(u.WorkDurationMs) * time.Millisecond).Round(100*time.Millisecond).String())
		}
		if !u.LastResponse.IsZero() {
			add("Usage", "Last response", u.LastResponse.Format(time.DateTime))
		}
		if !u.LastCompleted.IsZero() {
			add("Usage", "Last completed", u.LastCompleted.Format(time.DateTime))
		}
	}
	c.panelSeq++
	c.panelKind = "session"
	c.panel = &sessionpresentation.PanelView{
		ID:      c.panelSeq,
		Session: true,
		Fields:  fields,
	}
	c.publishLocked()
	return nil
}

type wireContextBreakdownCategory struct {
	ID     string `json:"id"`
	Label  string `json:"label"`
	Tokens int64  `json:"tokens"`
}

type wireContextBreakdownItem struct {
	Name   string `json:"name"`
	Path   string `json:"path,omitempty"`
	Tokens int64  `json:"tokens"`
}

type wireThreadContextReadResponse struct {
	ThreadID           string                         `json:"threadId"`
	Model              string                         `json:"model,omitempty"`
	ReasoningEffort    string                         `json:"reasoningEffort,omitempty"`
	UsedTokens         int64                          `json:"usedTokens"`
	ContextWindow      int64                          `json:"contextWindow,omitempty"`
	AutoCompactLimit   int64                          `json:"autoCompactLimit,omitempty"`
	UsageNoticePercent int64                          `json:"usageNoticePercent"`
	Estimated          bool                           `json:"estimated"`
	Categories         []wireContextBreakdownCategory `json:"categories"`
	Skills             []wireContextBreakdownItem     `json:"skills"`
	McpServers         []wireContextBreakdownItem     `json:"mcpServers"`
	Sources            []wireContextBreakdownItem     `json:"sources"`
}

func (c *directNativeConnection) openContextPanel(ctx context.Context) error {
	c.mu.Lock()
	thread := cmp.Or(c.displayedThread, c.mainThread)
	c.mu.Unlock()
	if thread == "" {
		c.mu.Lock()
		c.setFeedbackLocked("No active thread for context breakdown", true)
		c.publishLocked()
		c.mu.Unlock()
		return nil
	}
	var resp wireThreadContextReadResponse
	if err := c.wire.Call(ctx, "thread/context/read", map[string]string{"threadId": thread}, &resp); err != nil {
		return err
	}
	view := &sessionpresentation.ContextBreakdownView{
		Model:              resp.Model,
		ReasoningEffort:    resp.ReasoningEffort,
		UsedTokens:         resp.UsedTokens,
		ContextWindow:      resp.ContextWindow,
		AutoCompactLimit:   resp.AutoCompactLimit,
		UsageNoticePercent: resp.UsageNoticePercent,
		Estimated:          resp.Estimated,
		Categories:         make([]sessionpresentation.ContextBreakdownCategory, 0, len(resp.Categories)),
		Skills:             make([]sessionpresentation.ContextBreakdownItem, 0, len(resp.Skills)),
		McpServers:         make([]sessionpresentation.ContextBreakdownItem, 0, len(resp.McpServers)),
		Sources:            make([]sessionpresentation.ContextBreakdownItem, 0, len(resp.Sources)),
	}
	for _, cat := range resp.Categories {
		view.Categories = append(view.Categories, sessionpresentation.ContextBreakdownCategory{
			ID:     cat.ID,
			Label:  cat.Label,
			Tokens: cat.Tokens,
		})
	}
	for _, item := range resp.Skills {
		view.Skills = append(view.Skills, sessionpresentation.ContextBreakdownItem{
			Name:   item.Name,
			Path:   item.Path,
			Tokens: item.Tokens,
		})
	}
	for _, item := range resp.McpServers {
		view.McpServers = append(view.McpServers, sessionpresentation.ContextBreakdownItem{
			Name:   item.Name,
			Path:   item.Path,
			Tokens: item.Tokens,
		})
	}
	for _, item := range resp.Sources {
		view.Sources = append(view.Sources, sessionpresentation.ContextBreakdownItem{
			Name:   item.Name,
			Path:   item.Path,
			Tokens: item.Tokens,
		})
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	c.panelSeq++
	c.panelKind = "context"
	c.panel = &sessionpresentation.PanelView{
		ID:        c.panelSeq,
		Context:   view,
		Workspace: c.workspace,
	}
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) handlePanelAction(ctx context.Context, action sessionpresentation.PanelAction) error {
	c.mu.Lock()
	if c.panel == nil || (action.Panel != 0 && c.panel.ID != action.Panel) {
		c.mu.Unlock()
		return nil
	}
	kind := c.panelKind
	switch action.Kind {
	case sessionpresentation.PanelClose:
		c.panel = nil
		c.panelKind = ""
		c.publishLocked()
		c.mu.Unlock()
		return nil
	case sessionpresentation.PanelFeatures:
		if kind != "session" {
			c.mu.Unlock()
			return nil
		}
		id := c.panel.ID
		thread := cmp.Or(c.displayedThread, c.mainThread)
		name := pathdisplay.AgentDisplayName(c.threadCallers[thread])
		if thread == c.mainThread {
			name = "Main"
		}
		c.mu.Unlock()
		fields := c.readFeatureFields(ctx, thread, name)
		c.mu.Lock()
		defer c.mu.Unlock()
		if c.panel != nil && c.panel.ID == id && thread == cmp.Or(c.displayedThread, c.mainThread) {
			c.panel.FeatureFields = fields
			c.publishLocked()
		}
		return nil
	case sessionpresentation.PanelRefresh:
		c.mu.Unlock()
		if kind == "context" {
			return c.openContextPanel(ctx)
		}
		if kind == "session" {
			return c.openSessionPanel(ctx)
		}
		return c.openStatusPanel(ctx)
	default:
		c.mu.Unlock()
		return nil
	}
}

func (c *directNativeConnection) handleReference(ref sessionpresentation.ReferenceIntent) {
	c.mu.Lock()
	defer c.mu.Unlock()
	threadID := ref.Thread
	if threadID == "" {
		threadID = c.inputThread
	}
	if threadID == "" {
		threadID = c.mainThread
	}
	target := ref.Target
	c.effectSeq++
	c.effects = append(c.effects, sessionapi.NativeEffect{
		ID:     c.effectSeq,
		Thread: threadID,
		Target: &target,
		Selection: &sessionapi.NativeSelection{
			Description: ref.Description,
			Text:        ref.Text,
			Source:      ref.Source,
		},
	})
	c.publishLocked()
}

func (c *directNativeConnection) handleNotice(action sessionapi.NativeNoticeAction) {
	c.mu.Lock()
	defer c.mu.Unlock()
	current := sessionpresentation.Version{Attachment: c.attachID, Revision: c.revision}
	if !action.Version.SameAttachment(current) || action.Feedback != c.feedbackRev || c.feedbackText == "" {
		return
	}
	if action.Dismiss {
		c.setFeedbackLocked("", false)
		c.publishLocked()
		return
	}
	c.publishErrorDetailsLocked(c.mainThread, false,
		[]activity.Value{{Content: activityfeed.Content{Kind: "error", Body: c.feedbackText}}})
}

func (c *directNativeConnection) emitPresentationEffectLocked(feedback string) {
	c.effectSeq++
	c.effects = append(c.effects, sessionapi.NativeEffect{
		ID:     c.effectSeq,
		Thread: c.mainThread,
		Presentation: &sessionapi.NativePresentationEffect{
			LiveHidden:          c.liveHidden,
			InterruptLocked:     c.interruptLocked,
			PredictionsDisabled: c.predictionsDisabled,
		},
	})
	if feedback != "" {
		c.setFeedbackLocked(feedback, false)
	}
	c.publishLocked()
}

func (c *directNativeConnection) forkAndSwitchThread(ctx context.Context, promptText string) error {
	c.mu.Lock()
	mainID := c.mainThread
	c.mu.Unlock()
	if mainID == "" {
		return errors.New("no active thread")
	}
	var resp directThreadStartResponse
	if err := c.wire.Call(ctx, "thread/fork", map[string]any{"threadId": mainID}, &resp); err != nil {
		return fmt.Errorf("fork thread: %w", err)
	}
	reviews, reviewErr := c.loadHookReviews(ctx, resp.Thread.ID)
	c.mu.Lock()
	c.applyThreadBootstrapLocked(resp)
	c.hydrateThreadTurnsLocked(resp.Thread.ID, resp.Thread.Turns)
	if promptText != "" && len(reviews) > 0 {
		c.pendingForkPrompt = promptText
		c.setFeedbackLocked("Switched to forked thread; review hook trust to send prompt", false)
	} else {
		c.setFeedbackLocked("Switched to forked thread", false)
	}
	c.setHookReviewsLocked(reviews, reviewErr)
	c.publishLocked()
	c.mu.Unlock()
	c.scheduleThreadAuxiliary(resp.Thread.ID)
	if promptText != "" && len(reviews) == 0 {
		return c.startInputTurn(ctx, resp.Thread.ID, appserver.Input(promptText))
	}
	return nil
}
