package terminalsession

import (
	"fmt"
	"slices"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

// Follow-ups belong to the reply at the bottom, not the editable draft.
func (m *Main) showFollowUps(transcript *activityui.View) bool {
	v := m.session
	return len(v.FollowUps) != 0 && transcript.Following && !transcript.AnswerFocused() && !transcript.Empty() &&
		v.ReadOnly == sessionpresentation.Editable && !v.Admission.ReadOnly &&
		v.Questions.Call == nil && v.Questions.Count == 0 && v.Approvals.Count == 0 &&
		!m.Menu.Open() && !m.BTW.Open() && !m.Keybindings
}

type followUpBar struct {
	Rect
	rows    []terminalui.Hints
	actions []sessionpresentation.FollowUp
}

// Pack whole hints on a row, wrapping a long instruction under its key.
// Never make a clipped or sanitized instruction actionable.
func (f *MainFrame) drawFollowUps(actions []sessionpresentation.FollowUp) {
	const indent = "  "
	width := f.Feed.W - len(indent)
	if width < len("[F1] ")+2 {
		return
	}
	var rows []terminalui.Hints
	for i, action := range actions {
		if panelText(action.Text) != action.Text {
			return
		}
		hint := terminalui.Hint{Key: fmt.Sprintf("[F%d]", i+1), Label: action.Text, Action: byte(i + 1)}
		if n := len(rows); n > 0 {
			joined := append(rows[n-1], hint)
			if ansi.StringWidth(joined.Render()) <= width {
				rows[n-1] = joined
				continue
			}
		}
		limit := width - len(hint.Key) - 1
		label := hint.Label
		if ansi.StringWidth(label) > limit {
			// Word wrapping alone can leave trailing hyphens beyond the edge.
			label = ansi.Hardwrap(ansi.Wrap(label, limit, ""), limit, true)
		}
		for line := range strings.SplitSeq(label, "\n") {
			hint.Label = line
			rows = append(rows, terminalui.Hints{hint})
			hint.Key = "    "
		}
	}
	if len(rows)+2 > f.Feed.H {
		return
	}
	f.Feed.H -= len(rows)
	y := f.Feed.Y + f.Feed.H
	for i, row := range rows {
		f.Rows[y+i] = indent + row.Render()
	}
	f.followUps = &followUpBar{Rect{len(indent), y, width, len(rows)}, rows, slices.Clone(actions)}
}

// Both input paths use the last delivered frame. A new publication cannot
// silently retarget a click or function key before the next paint.
func (in FrameInput) followUp(state *Interaction, index byte) *sessionpresentation.FollowUp {
	bar := state.Frame.followUps
	if bar == nil || index == 0 || int(index) > len(bar.actions) ||
		in.Playback || state.Selection != nil || in.Shell.Focus != 0 ||
		state.Frame.Width != in.Width || len(state.Frame.Rows) != in.Height ||
		state.Frame.Source != in.SourceContext() || !in.Main.showFollowUps(in.displayedTranscript()) ||
		!slices.Equal(in.Main.session.FollowUps, bar.actions) {
		return nil
	}
	return &bar.actions[index-1]
}
