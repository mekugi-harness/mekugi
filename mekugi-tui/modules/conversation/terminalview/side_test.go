package terminalview_test

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

var followUp = presentation.SideView{
	History: []presentation.SideExchange{{
		Question: "What happens if I close the browser during a turn?",
		Answer:   []presentation.Answer{{Text: "The thread keeps running on the execution machine."}},
	}},
	Question:         "Where can I find the thread?",
	AttachmentNotice: "Image unavailable.",
	Alert:            true,
	Status:           "Machine disconnected.",
}

func TestUISnapshotSideFollowUp(t *testing.T) {
	var rows []string
	for _, theme := range []diffrender.Theme{diffrender.DarkTheme, diffrender.LightTheme, diffrender.TerminalTheme} {
		frame := terminalview.Side(followUp, &terminalui.Painter{Theme: theme}, followUp.Status, 42, 12, 0)
		rows = append(rows, frame.Rows...)
		rows = append(rows, "plain after dock")
	}
	uisnapshot.AssertTerminal(t, "testdata/snapshots/side-follow-up.txt", rows, 42)
}

func TestUISnapshotSideIntelligentAnswer(t *testing.T) {
	view := presentation.SideView{
		Question: "How many replicas?",
		Answer:   []presentation.Answer{{Text: "Estimate\n```mekugi-view\n" + previewUI + "\n```"}},
	}
	frame := terminalview.Side(view, &terminalui.Painter{Theme: diffrender.DarkTheme}, "Answered", 62, 12, 0)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/side-intelligent-answer.txt", append(frame.Rows, "plain after dock"), 62)
}

func TestSideScrollAndCopy(t *testing.T) {
	frame := terminalview.Side(followUp, &terminalui.Painter{}, followUp.Status, 60, 4, 100)
	if frame.Scroll != len(frame.CopyAnswer)-2 || !strings.Contains(frame.Rows[1], followUp.History[0].Question) {
		t.Fatalf("scroll to first exchange: %+v", frame)
	}
	if got := ansi.Strip(strings.Join(frame.CopyAnswer, "\n")); got != "What happens if I close the browser during a turn?\nThe thread keeps running on the execution machine.\n\nWhere can I find the thread?\nImage unavailable.\nMachine disconnected." {
		t.Fatalf("copy: %q", got)
	}
}
