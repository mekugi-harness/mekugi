package launch

import (
	"bufio"
	"context"
	"encoding/base64"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

const reloadStateEnv = "MEKUGI_RELOAD_STATE_FILE"

// Only ordinary editable contents cross exec. A reload carries no undo,
// questions, secrets, pending submissions, or authority to delete a path.
type reloadState struct {
	Workspace, Main, Side, SideFirstTurn string
	Displayed, Input                     string
	MainDraft, SideDraft                 composer.Draft
	warning                              string
}

func (c *directNativeConnection) reloadSide() (string, string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.sideThread, c.sideFirstTurn
}

// Capture after retirement resolves outstanding submissions and before the
// runtime deletes the clipboard and restored-queue images it owns.
func (state *reloadState) capture(c *nativeClient) {
	v := c.event.Frame.View
	*state = reloadState{
		Workspace: v.Info.Workspace, Main: v.Main.ID, Displayed: v.Displayed.ID,
		Input: v.Main.ID, MainDraft: c.editor("main").Draft.Editable(),
	}
	if id, first := c.connection.reloadSide(); id != "" && id == v.SideThread.ID {
		state.Side, state.SideFirstTurn, state.Input = id, first, v.Input.ID
		state.SideDraft = c.editor("side:" + id).Draft.Editable()
	} else if state.Displayed == v.SideThread.ID {
		// Closing or replacing One-off may have finished before its
		// publication reached this client. Never reattach that old slot.
		state.Displayed = state.Main
	}
	for _, draft := range []*composer.Draft{&state.MainDraft, &state.SideDraft} {
		if !validReloadDraft(*draft) {
			state.warning = "Could not save invalid draft metadata for reload"
			return
		}
		for i, image := range draft.Images {
			if !c.ownedImages[image.Path] {
				continue
			}
			data, err := os.ReadFile(image.Path)
			if err != nil {
				state.warning = "Could not save a draft image for reload"
				return
			}
			draft.Images[i].Path = "data:" + http.DetectContentType(data) + ";base64," + base64.StdEncoding.EncodeToString(data)
		}
	}
}

func (s *reloadState) empty() bool {
	return s.Side == "" && s.Displayed == s.Main && s.MainDraft.Text == ""
}

func reloadFilePrefix() string { return fmt.Sprintf("mekugi-reload-%d-", os.Getpid()) }

func (s *reloadState) save() (string, error) {
	if s.warning != "" {
		return "", errors.New(s.warning)
	}
	file, err := os.CreateTemp("", reloadFilePrefix()+"*")
	if err != nil {
		return "", err
	}
	// Bind the contents to the one-use filename before trusting the path
	// supplied by the environment for removal.
	_, err = fmt.Fprintln(file, filepath.Base(file.Name()))
	if err == nil {
		err = json.MarshalWrite(file, s, json.OmitZeroStructFields(true))
	}
	if err = errors.Join(err, file.Close()); err != nil {
		_ = os.Remove(file.Name())
		return "", err
	}
	return file.Name(), nil
}

func takeReloadState() *reloadState {
	path, ok := os.LookupEnv(reloadStateEnv)
	if !ok {
		return nil
	}
	_ = os.Unsetenv(reloadStateEnv)
	failed := &reloadState{warning: "Could not restore drafts and view after reload"}
	base := filepath.Base(path)
	if !strings.HasPrefix(base, reloadFilePrefix()) || path != filepath.Join(os.TempDir(), base) {
		return failed
	}
	file, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NONBLOCK|syscall.O_NOFOLLOW, 0)
	if err != nil {
		return failed
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil || info.Mode() != 0o600 {
		return failed
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || int(stat.Uid) != os.Geteuid() || stat.Nlink != 1 {
		return failed
	}
	reader := bufio.NewReader(file)
	if header, err := reader.ReadSlice('\n'); err != nil || string(header) != base+"\n" {
		return failed
	}
	if err := os.Remove(path); err != nil {
		return failed
	}
	var state reloadState
	if json.UnmarshalRead(reader, &state, json.RejectUnknownMembers(true)) != nil ||
		state.Main == "" || state.Workspace == "" || state.Side == state.Main ||
		state.Input != state.Main && (state.Side == "" || state.Input != state.Side) ||
		state.Side == "" && (state.SideFirstTurn != "" || state.SideDraft.Text != "") ||
		!validReloadDraft(state.MainDraft) || !validReloadDraft(state.SideDraft) {
		return failed
	}
	return &state
}

func validReloadDraft(d composer.Draft) bool {
	boundary := func(n int) bool {
		return n >= 0 && (n == len(d.Text) || n < len(d.Text) && utf8.RuneStart(d.Text[n]))
	}
	if d.CursorBack < 0 || d.CursorBack > len(d.Text) || !boundary(d.Cursor()) {
		return false
	}
	end := 0
	for _, span := range d.Spans() {
		if span.Start < end || span.End <= span.Start || !boundary(span.Start) || !boundary(span.End) ||
			span.Start < d.Cursor() && d.Cursor() < span.End {
			return false
		}
		end = span.End
	}
	for i, image := range d.Images {
		if image.Path == "" || i > 0 && d.Images[i-1].End > image.Start || d.Text[image.Start:image.End] != fmt.Sprintf("[Image %d]", i+1) {
			return false
		}
	}
	for _, token := range d.Selections {
		if token.Text == "" || !strings.HasPrefix(d.Text[token.Start:token.End], composer.SelectionPrefix) {
			return false
		}
	}
	for _, token := range d.Skills {
		if token.Name == "" || token.Path == "" || d.Text[token.Start:token.End] != "$"+token.Name {
			return false
		}
	}
	return true
}

func (s *reloadState) attachment(resume string) *directReconnectState {
	if s == nil || s.warning != "" {
		return nil
	}
	if s.Main != resume {
		*s = reloadState{warning: "Reload state belongs to another session"}
		return nil
	}
	if s.Side == "" {
		return nil
	}
	displayed := sessionpresentation.Thread{ID: s.Input, Caller: "/root"}
	if s.Input == s.Side {
		displayed.Caller = sessionpresentation.SideCaller
	}
	return &directReconnectState{main: s.Main, reloadWorkspace: s.Workspace, side: s.Side, sideFirstTurn: s.SideFirstTurn, input: s.Input, displayed: displayed}
}

func (s *reloadState) install(ctx context.Context, c *nativeClient, connection *directNativeConnection) {
	if s == nil || s.warning != "" {
		return
	}
	connection.mu.Lock()
	main, workspace, side := connection.mainThread, connection.workspace, connection.sideThread
	connection.mu.Unlock()
	if main != s.Main || workspace != s.Workspace {
		*s = reloadState{warning: "Reload state does not match the resumed workspace or session"}
		return
	}
	if s.Displayed != main && s.Displayed != s.Side {
		c.reloadChild = s.Displayed
	}
	install := func(key string, draft *composer.Draft) {
		for i, image := range draft.Images {
			if !strings.HasPrefix(image.Path, "data:image/") {
				continue
			}
			path, err := snapshotQueuedImage(ctx, image.Path)
			if err != nil {
				s.warning = "Could not restore a draft image after reload"
				return
			}
			c.ownedImages[path] = true
			draft.Images[i].Path = path
		}
		c.editor(key).Replace(*draft)
		*draft = composer.Draft{}
	}
	install("main", &s.MainDraft)
	if s.Side != "" {
		if side != s.Side {
			s.warning = "Could not reopen One-off after reload"
		} else {
			install("side:"+side, &s.SideDraft)
		}
	}
}

// The family arrives after Main. A display request made by the user clears
// this pending choice. Resolve its current caller only from this Main's roster.
func (c *nativeClient) restoreReloadChild() {
	id, family := c.reloadChild, c.event.Frame.Family
	if id == "" || family == nil {
		return
	}
	c.reloadChild = ""
	if family.Root == c.event.Frame.View.Main.ID && family.Agents != nil {
		for _, row := range family.Agents.Roster {
			if row.Agent.Thread == id && !row.Agent.NonAttachable {
				c.displayThread(sessionpresentation.Thread{ID: id, Caller: row.Agent.Name})
				return
			}
		}
	}
	if v := c.event.Frame.View; v.Displayed.ID != v.Main.ID {
		c.displayThread(v.Main)
	}
	c.notice = reloadNotices(c.notice, "The previously displayed delegate is unavailable")
}

func printUnsentDraft(out io.Writer, thread, text string) {
	if text == "" {
		return
	}
	label := "Unsent draft"
	if thread != "" {
		label += " (session " + thread + ")"
	}
	fmt.Fprintln(out, textsanitize.Safe(label+":\n"+text, false))
}

func (s *reloadState) printRemaining(out io.Writer) {
	if s == nil {
		return
	}
	printUnsentDraft(out, "", s.MainDraft.Text)
	printUnsentDraft(out, s.Side, s.SideDraft.Text)
	s.MainDraft, s.SideDraft = composer.Draft{}, composer.Draft{}
}
