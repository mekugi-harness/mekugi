package terminalsession

import (
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activityview "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	changeview "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/terminalview"
)

// Views configures the terminal renderer painters for a native attachment.
type Views struct {
	ChildReplySummary bool
}

// NewThreadView constructs the child conversation/roster painter.
func (v Views) NewThreadView() *activityview.View {
	view := activityview.NewView()
	view.ChildReplySummary = v.ChildReplySummary
	return view
}

// NewAttachment constructs the actual terminal independently of source scopes.
func (v Views) NewAttachment(theme diffrender.Theme) *Attachment {
	u := &Attachment{
		Main: new(Main), Prompts: new(Prompts),
		Transcript: activityview.NewView(), Agents: v.NewThreadView(), Diff: new(DiffScreen),
	}
	u.Transcript.Conversation = true
	u.Transcript.ChildReplySummary = v.ChildReplySummary
	u.Agents.ChildrenOnly, u.Agents.Bare = true, true
	u.RosterLabel, u.Theme = "Agents", theme
	u.AuxiliaryLabel, u.Auxiliary = "Diff", changeview.NewPane("", theme)
	return u
}

// ReplaceConversation retires transcript navigation while preserving painters
// and the terminal's independent layout, prompts and output surfaces.
// Source: apps/mekugi/internal/router/app_server_commands.go:169:177@eb3d0b22.
func (v Views) ReplaceConversation(terminal *Attachment) {
	painter := terminal.Transcript.Painter
	terminal.Transcript = activityview.NewView()
	terminal.Transcript.Painter, terminal.Transcript.Conversation = painter, true
	terminal.Transcript.ChildReplySummary = v.ChildReplySummary
	if terminal.Agents != nil {
		painter = terminal.Agents.Painter
		terminal.Agents = v.NewThreadView()
		terminal.Agents.Painter = painter
		terminal.Agents.ChildrenOnly, terminal.Agents.Bare = true, true
	}
}
