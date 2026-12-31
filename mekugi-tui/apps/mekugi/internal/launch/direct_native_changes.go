package launch

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"maps"
	"path/filepath"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	changes "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

type nativeEditItem struct{ thread, turn, item string }

type nativeCapturedFile struct {
	chunk          changes.Chunk
	path           string
	gitCaptureID   string
	added, removed int
}

type directChangeOrigin struct {
	ChangeID       string   `json:"changeId"`
	Sequence       uint64   `json:"sequence"`
	ThreadID       string   `json:"threadId"`
	AuthorThreadID *string  `json:"authorThreadId"`
	SourceKind     string   `json:"sourceKind"`
	SourceLabel    string   `json:"sourceLabel"`
	TurnID         string   `json:"turnId"`
	ItemID         string   `json:"itemId"`
	Workspace      string   `json:"workspace"`
	Paths          []string `json:"paths"`
}

func mergeDirectChangeOrigin(dst, src directChangeOrigin) directChangeOrigin {
	if dst.ChangeID == "" {
		dst.ChangeID = src.ChangeID
	}
	if dst.Sequence == 0 {
		dst.Sequence = src.Sequence
	}
	dst.ThreadID = cmp.Or(dst.ThreadID, src.ThreadID)
	if dst.AuthorThreadID == nil {
		dst.AuthorThreadID = src.AuthorThreadID
	}
	dst.SourceKind = cmp.Or(dst.SourceKind, src.SourceKind)
	dst.SourceLabel = cmp.Or(dst.SourceLabel, src.SourceLabel)
	dst.TurnID = cmp.Or(dst.TurnID, src.TurnID)
	dst.ItemID = cmp.Or(dst.ItemID, src.ItemID)
	dst.Workspace = cmp.Or(dst.Workspace, src.Workspace)
	if len(src.Paths) > 0 && !slices.Equal(dst.Paths, src.Paths) {
		seen := make(map[string]struct{}, len(dst.Paths)+len(src.Paths))
		paths := make([]string, 0, len(dst.Paths)+len(src.Paths))
		for _, p := range dst.Paths {
			if _, ok := seen[p]; !ok {
				seen[p] = struct{}{}
				paths = append(paths, p)
			}
		}
		for _, p := range src.Paths {
			if _, ok := seen[p]; !ok {
				seen[p] = struct{}{}
				paths = append(paths, p)
			}
		}
		dst.Paths = paths
	}
	return dst
}

type directChangeTurn struct {
	changes.Turn
	ChangeIDs []string `json:"changeIds"`
}

type directThreadChangesResponse struct {
	Turns      []directChangeTurn   `json:"turns"`
	Workspace  string               `json:"workspace"`
	Incomplete bool                 `json:"incomplete"`
	Changes    []directChangeOrigin `json:"changes"`
	Files      []directChangeFile   `json:"files"`
	NextCursor string               `json:"nextCursor"`
}

type directChangeFile struct {
	CatalogState  *changes.CatalogState `json:"catalogState"`
	Path          string                `json:"path"`
	AbsolutePath  string                `json:"absolutePath"`
	ChangeIDs     []string              `json:"changeIds"`
	MovedFrom     string                `json:"movedFrom"`
	Status        string                `json:"status"`
	UnifiedDiff   string                `json:"unifiedDiff"`
	Additions     int                   `json:"additions"`
	Deletions     int                   `json:"deletions"`
	IsBinary      bool                  `json:"isBinary"`
	CoverageNotes []string              `json:"coverageNotes"`
	Generated     bool                  `json:"generated"`
}

func (c *directNativeConnection) requestChanges(threadID string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if displayed := cmp.Or(c.displayedThread, c.mainThread); displayed == "" ||
		(threadID != "" && threadID != displayed) {
		return
	}
	select {
	case c.reviewPending <- struct{}{}:
	default:
	}
}

// Family counts are independent of the selected Saved Diff, and a burst of
// capture publications needs at most one additional native read.
func (c *directNativeConnection) requestRosterCounts() {
	select {
	case c.rosterCountsPending <- struct{}{}:
	default:
	}
}

func (c *directNativeConnection) rosterCountsLoop() {
	for {
		select {
		case <-c.ctx.Done():
			return
		case <-c.rosterCountsPending:
		}
		c.mu.Lock()
		root, displayed := c.mainThread, c.displayedThread
		c.mu.Unlock()
		if root != "" {
			c.refreshLineCounts(root, root)
			if displayed != "" && displayed != root {
				c.refreshLineCounts(root, displayed)
			}
		}
	}
}

// Scope the overall net to the selected thread (the whole family at Main).
// Summing caller rows would double count edits one caller undid for another.
func (c *directNativeConnection) refreshLineCounts(root, thread string) {
	var response struct {
		FileCount int `json:"fileCount"`
		Added     int `json:"totalAdditions"`
		Removed   int `json:"totalDeletions"`
		Callers   []struct {
			Thread  string `json:"threadId"`
			Added   int    `json:"additions"`
			Removed int    `json:"deletions"`
		} `json:"callers"`
	}
	if c.wire.Call(c.ctx, "thread/changes/read", map[string]any{
		"threadId": thread, "callerCountsOnly": true, "includeExternal": false,
	}, &response) != nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.mainThread != root {
		return
	}
	if response.FileCount == 0 {
		delete(c.threadNetCounts, thread)
	} else {
		if c.threadNetCounts == nil {
			c.threadNetCounts = make(map[string]diffmodel.Counts)
		}
		c.threadNetCounts[thread] = diffmodel.Counts{Added: response.Added, Removed: response.Removed}
	}
	if thread == root {
		c.rosterCounts = make(map[string]diffmodel.Counts, len(response.Callers))
		for _, row := range response.Callers {
			c.rosterCounts[row.Thread] = diffmodel.Counts{Added: row.Added, Removed: row.Removed}
		}
	}
	c.publishLocked()
}

func (c *directNativeConnection) reviewLoop() {
	for {
		select {
		case <-c.ctx.Done():
			return
		case <-c.reviewPending:
			c.mu.Lock()
			thread := cmp.Or(c.displayedThread, c.mainThread)
			c.reviewRev++
			rev := c.reviewRev
			c.mu.Unlock()
			c.refreshChanges(thread, rev)
		}
	}
}

var errChangePatchLimit = errors.New("patch exceeds the terminal renderer's source limit; use mchanges for the captured patch")

func (c *directNativeConnection) readChangePages(ctx context.Context, params map[string]any) (directThreadChangesResponse, error) {
	var response directThreadChangesResponse
	var patchBytes int
	originIndex := make(map[string]int)
	err := c.walkChangePages(ctx, params, func(page directThreadChangesResponse) {
		response.Workspace = cmp.Or(response.Workspace, page.Workspace)
		response.Turns = append(response.Turns, page.Turns...)
		response.Incomplete = response.Incomplete || page.Incomplete

		for _, origin := range page.Changes {
			if idx, exists := originIndex[origin.ChangeID]; exists {
				response.Changes[idx] = mergeDirectChangeOrigin(response.Changes[idx], origin)
			} else {
				originIndex[origin.ChangeID] = len(response.Changes)
				response.Changes = append(response.Changes, mergeDirectChangeOrigin(directChangeOrigin{}, origin))
			}
		}
	}, func(file directChangeFile) error {
		patchBytes += len(file.UnifiedDiff)
		if patchBytes > diffrender.MaxSourceBytes {
			return errChangePatchLimit
		}
		response.Files = append(response.Files, file)
		return nil
	})
	return response, err
}

func (c *directNativeConnection) walkChangePages(ctx context.Context, params map[string]any, visitPage func(directThreadChangesResponse), visitFile func(directChangeFile) error) error {
	var pending *directChangeFile
	var fragments strings.Builder
	flush := func() error {
		if pending == nil {
			return nil
		}
		pending.UnifiedDiff = fragments.String()
		err := visitFile(*pending)
		pending = nil
		fragments.Reset()
		return err
	}
	seen := make(map[string]bool)
	for {
		var page directThreadChangesResponse
		if err := c.wire.Call(ctx, "thread/changes/read", params, &page); err != nil {
			return err
		}
		if visitPage != nil {
			visitPage(page)
		}
		for _, file := range page.Files {
			if pending == nil || cmp.Or(pending.AbsolutePath, pending.Path) != cmp.Or(file.AbsolutePath, file.Path) ||
				!slices.Equal(pending.ChangeIDs, file.ChangeIDs) {
				if err := flush(); err != nil {
					return err
				}
				pending = &file
			}
			if len(file.UnifiedDiff) > diffrender.MaxSourceBytes-fragments.Len() {
				return errChangePatchLimit
			}
			fragments.WriteString(file.UnifiedDiff)
		}
		if page.NextCursor == "" {
			return flush()
		}
		if seen[page.NextCursor] {
			return errors.New("saved diff cursor did not advance")
		}
		seen[page.NextCursor] = true
		params["cursor"] = page.NextCursor
	}
}

func capturedFileFor(f directChangeFile, origin directChangeOrigin, workspace, caller string) nativeCapturedFile {
	workspace = cmp.Or(origin.Workspace, workspace)
	path := cmp.Or(f.AbsolutePath, f.Path)
	beforePath, afterPath := path, path
	if f.MovedFrom != "" {
		beforePath = f.MovedFrom
		if !filepath.IsAbs(beforePath) && filepath.IsAbs(workspace) {
			beforePath = filepath.Join(workspace, beforePath)
		}
	}
	switch f.Status {
	case "A":
		beforePath = ""
	case "D":
		afterPath = ""
	}
	chunk := changes.Chunk{
		Key: origin.ChangeID + ":" + path, Workspace: workspace, CaptureOrder: origin.Sequence,
		Generated: f.Generated,
		Review: diffmodel.ReviewFile{BeforePath: beforePath, AfterPath: afterPath, Diff: f.UnifiedDiff,
			Binary: f.IsBinary, Incomplete: strings.Join(f.CoverageNotes, "; ")},
		Origin: changes.Origin{Change: origin.ChangeID, Caller: caller, Source: origin.SourceLabel},
	}
	if f.CatalogState != nil {
		chunk.Catalog = *f.CatalogState
		chunk.Deferred = true
	}
	return nativeCapturedFile{chunk: chunk, path: path, added: f.Additions, removed: f.Deletions}
}

func (r directThreadChangesResponse) captureChunks(workspace string, callers map[string]string) []changes.Chunk {
	origins := make(map[string]directChangeOrigin, len(r.Changes))
	for _, origin := range r.Changes {
		origins[origin.ChangeID] = origin
	}
	chunks := make([]changes.Chunk, 0, len(r.Files))
	for _, file := range r.Files {
		if len(file.ChangeIDs) != 1 {
			continue
		}
		origin, ok := origins[file.ChangeIDs[0]]
		if !ok {
			continue
		}
		caller := ""
		if origin.AuthorThreadID != nil {
			caller = cmp.Or(callers[*origin.AuthorThreadID], *origin.AuthorThreadID)
		}
		chunks = append(chunks, capturedFileFor(file, origin, workspace, caller).chunk)
	}
	return chunks
}

func (c *directNativeConnection) refreshChanges(threadID string, rev uint64) {
	resp, err := c.readChangePages(c.ctx, map[string]any{"threadId": threadID, "catalogOnly": true, "perCapture": true, "includeTurns": true,
		"includeExternal": true, "includeEphemeral": true, "limit": 4096})
	c.mu.Lock()
	if c.closed || c.ctx.Err() != nil || threadID != cmp.Or(c.displayedThread, c.mainThread) {
		c.mu.Unlock()
		return
	}
	var review changes.ReviewView
	if c.review != nil && c.reviewThread == threadID {
		review = *c.review
	}
	workspace := cmp.Or(resp.Workspace, c.workspace)
	callers := maps.Clone(c.threadCallers)
	c.mu.Unlock()
	if err != nil {
		if review.Revision != 0 && review.Failure == err.Error() && review.Workspace == workspace {
			return
		}
		review.Failure = err.Error()
	} else {
		coverage := ""
		if resp.Incomplete {
			coverage = "Partial capture"
		}
		chunks := resp.captureChunks(workspace, callers)
		turns := make([]changes.Turn, 0, len(resp.Turns))
		membership := make(map[string]string)
		for _, group := range resp.Turns {
			group.ID = cmp.Or(group.ID, "?")
			turns = append(turns, group.Turn)
			for _, id := range group.ChangeIDs {
				membership[id] = group.ID
			}
		}
		for i := range chunks {
			chunks[i].Turn = membership[chunks[i].Change]
		}
		files := changes.GroupCaptures(chunks)
		if review.Revision != 0 && review.Failure == "" && review.Workspace == workspace && review.Coverage == coverage && slices.Equal(review.Turns, turns) &&
			slices.EqualFunc(review.Files, files, func(a, b changes.File) bool {
				return a.Path == b.Path && slices.EqualFunc(a.Chunks, b.Chunks, func(prior, next changes.Chunk) bool {
					prior.Highlighted = next.Highlighted
					return prior == next
				})
			}) {
			return
		}
		review.Failure, review.Coverage = "", coverage
		review.Turns = turns
		review.Publication = review.Publication.With(files)
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed || c.ctx.Err() != nil || threadID != cmp.Or(c.displayedThread, c.mainThread) {
		return
	}
	review.Revision, review.Workspace = rev, workspace
	c.reviewThread, c.review, c.reviewFiles = threadID, &review, nil
	c.publishLocked()
}

func (c *directNativeConnection) readReviewFile(ctx context.Context, req changes.FileRequest) (changes.FilePatch, error) {
	c.mu.Lock()
	if c.review == nil || c.reviewThread != req.Thread || c.review.Revision != req.Revision {
		c.mu.Unlock()
		return changes.FilePatch{}, nil
	}
	review, index := c.review, c.reviewFiles
	if c.reviewScope != req.Turn {
		index = nil
	}
	ws, callers := review.Workspace, maps.Clone(c.threadCallers)
	c.mu.Unlock()
	if index == nil {
		// Match the pane's turn-local move chains, even if another turn
		// renamed and reused a path. Index only the requested scope.
		files := changes.TurnFiles(review.Files, req.Turn)
		index = make(map[string]*changes.File, len(files))
		for i := range files {
			index[files[i].Key()] = &files[i]
		}
		c.mu.Lock()
		if c.review == review {
			c.reviewScope, c.reviewFiles = req.Turn, index
		}
		c.mu.Unlock()
	}
	if index[req.Key] == nil {
		return changes.FilePatch{}, nil
	}
	member := *index[req.Key]
	patch, err := c.readMemberPatch(ctx, req, member, ws, callers)
	if err != nil || !req.CountsOnly {
		return patch, err
	}
	count := patch.Resolve(member, member, req.Caller).NetCounts()
	return changes.FilePatch{Counts: &count}, nil
}

func (c *directNativeConnection) readMemberPatch(ctx context.Context, req changes.FileRequest, member changes.File, ws string, callers map[string]string) (changes.FilePatch, error) {
	// Catalog origins can span renames and independent reuse of old paths.
	// Admit only capture identities from this immutable catalog group.
	pathSet := make(map[string]bool)
	keys := make(map[string]bool)
	var sequence uint64
	composed := len(member.Chunks) > 1
	var previous string
	for i, chunk := range member.Chunks {
		keys[chunk.Key] = true
		sequence = max(sequence, chunk.CaptureOrder)
		for _, path := range []string{chunk.Review.BeforePath, chunk.Review.AfterPath} {
			if path != "" {
				pathSet[path] = true
			}
		}
		if !chunk.Deferred || chunk.Review.Incomplete != "" || i > 0 && chunk.Catalog.Before != previous ||
			req.Caller != "" && changes.CallerKey(chunk.Caller) != req.Caller {
			composed = false
		}
		previous = chunk.Catalog.After
	}
	params := map[string]any{"threadId": req.Thread, "paths": slices.Sorted(maps.Keys(pathSet)), "cursor": fmt.Sprintf("%d:0", sequence), "limit": 100, "includeExternal": true, "includeEphemeral": true}
	if req.Turn != "" {
		ids := make([]string, 0, len(member.Chunks))
		for _, chunk := range member.Chunks {
			ids = append(ids, chunk.Change)
		}
		params["changeIds"] = ids
	}
	// A continuous history at one path needs only its endpoint patch when
	// no caller edits are hidden. Intermediate churn is not a display cost.
	if composed && len(pathSet) == 1 {
		response, err := c.readChangePages(ctx, maps.Clone(params))
		if err != nil {
			return changes.FilePatch{}, err
		}
		// The native reply can omit a patch that exceeds its wire budget.
		// Try paged captures before treating it as a terminal display limit.
		if len(response.Files) == 1 && len(response.Files[0].CoverageNotes) == 0 {
			f := response.Files[0]
			path := cmp.Or(f.AbsolutePath, f.Path)
			if len(f.ChangeIDs) == len(keys) && !slices.ContainsFunc(f.ChangeIDs, func(id string) bool { return !keys[id+":"+path] }) {
				net := capturedFileFor(f, directChangeOrigin{}, ws, "").chunk.Review
				return changes.FilePatch{Net: &net}, nil
			}
		}
		// A reused path may include a different file identity. Fall through
		// to the capture-key join rather than presenting its edits here.
	}
	params["perCapture"] = true
	if len(member.Chunks) > 1 {
		file, err := c.composeReviewFile(ctx, maps.Clone(params), member, req.Caller)
		if file != nil || err != nil {
			return changes.FilePatch{Composed: file}, err
		}
	}
	resp, err := c.readChangePages(ctx, params)
	if errors.Is(err, errChangePatchLimit) && len(member.Chunks) > 1 {
		return changes.FilePatch{}, fmt.Errorf("selected capture history: %w", err)
	}
	if err != nil {
		return changes.FilePatch{}, err
	}
	chunks := resp.captureChunks(ws, callers)
	chunks = slices.DeleteFunc(chunks, func(chunk changes.Chunk) bool { return !keys[chunk.Key] })
	if len(chunks) != len(keys) {
		return changes.FilePatch{}, errors.New("saved patch unavailable for this capture")
	}
	highlights := make(map[string]bool, len(member.Chunks))
	for _, chunk := range member.Chunks {
		highlights[chunk.Key] = chunk.Highlighted
	}
	for i := range chunks {
		chunks[i].Highlighted = highlights[chunks[i].Key]
	}
	return changes.FilePatch{Captures: chunks}, nil
}

// composeReviewFile joins chronological scoped patches to their catalog origins.
func (c *directNativeConnection) composeReviewFile(ctx context.Context, params map[string]any, member changes.File, caller string) (*changes.File, error) {
	catalog := make(map[string]changes.Chunk, len(member.Chunks))
	for _, chunk := range member.Chunks {
		catalog[chunk.Key] = chunk
	}
	var readErr error
	var last uint64
	stopped := errors.New("capture composition stopped")
	visible, composeErr := member.Compose(caller, func(yield func(changes.Chunk) bool) {
		readErr = c.walkChangePages(ctx, params, nil, func(f directChangeFile) error {
			if len(f.ChangeIDs) != 1 {
				return errors.New("missing saved capture identity")
			}
			key := f.ChangeIDs[0] + ":" + cmp.Or(f.AbsolutePath, f.Path)
			chunk, ok := catalog[key]
			if !ok {
				return nil
			}
			if chunk.CaptureOrder < last {
				return errors.New("saved capture order changed")
			}
			last = chunk.CaptureOrder
			delete(catalog, key)
			chunk.Review = capturedFileFor(f, directChangeOrigin{}, chunk.Workspace, chunk.Caller).chunk.Review
			chunk.Deferred = false
			if !yield(chunk) {
				return stopped
			}
			return nil
		})
	})
	if readErr != nil && !errors.Is(readErr, stopped) {
		return nil, readErr
	}
	if composeErr == nil {
		if len(catalog) != 0 {
			return nil, errors.New("saved patch unavailable for this capture")
		}
		var size int
		for _, chunk := range visible.Chunks {
			size += len(chunk.Review.Diff)
			if size > diffrender.MaxSourceBytes {
				return nil, errChangePatchLimit
			}
		}
		return &visible, nil
	}
	// Inconsistent captures remain reviewable separately within the render budget.
	return nil, nil
}

func capturedFileNote(chunk changes.Chunk) string {
	note := chunk.Source + " · " + chunk.Change
	if chunk.Review.Incomplete != "" {
		note += " · " + chunk.Review.Incomplete
	}
	if chunk.Review.Binary {
		note += " · Binary"
	}
	return note
}

func (c *directNativeConnection) capturedDetailValuesLocked(rec *directItemRecord) []activity.Value {
	key := nativeEditItem{rec.threadID, rec.turnID, rec.id}
	receipt := c.editReceipts[key]
	values := make([]activity.Value, 0, len(receipt.files))
	for _, file := range receipt.files {
		chunk := file.chunk
		values = append(values, activity.Value{
			Path: file.absolutePath(), Workdir: chunk.Workspace, Effect: true, Exited: true, CaptureID: chunk.Change,
			Content: activityfeed.Content{
				Kind: "op", Verb: chunk.Review.Action().Title(),
				Label: pathdisplay.ForWorkspace(chunk.Workspace, file.path),
				Body:  capturedFileNote(chunk),
				Code:  chunk.Review.Diff, Lang: "diff",
			},
		})
	}
	return values
}
