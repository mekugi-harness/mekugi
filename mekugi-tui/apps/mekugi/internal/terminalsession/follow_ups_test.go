package terminalsession

import (
	"fmt"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func followUpTerminal(width int) *Attachment {
	ui := &Attachment{
		Main: &Main{}, Prompts: &Prompts{}, Width: width, Height: 15,
		Transcript: activityui.NewView(), Agents: activityui.NewView(),
	}
	ui.Theme = diffrender.DarkTheme
	ui.Transcript.Painter.Theme = ui.Theme
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	v := sessionpresentation.View{
		Main: thread, Displayed: thread, Input: thread,
		FollowUps: []sessionpresentation.FollowUp{
			{Thread: "main", Turn: "one", Text: "Inspect logs"},
			{Thread: "main", Turn: "one", Text: "Investigate the failed health check"},
			{Thread: "main", Turn: "one", Text: "Retry deployment"},
		},
	}
	v.Draft.Draft.Text = "Keep this draft"
	ui.Main.Update(v)
	ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
		Seq: 1, Agent: "Main", Kind: "text", ItemComplete: true, Text: "The staging health check failed.",
	}}}, activityui.Display{Caller: "/root"})
	return ui
}

func paintFollowUps(t *testing.T, ui *Attachment) {
	t.Helper()
	frame, err := ui.Frame.Render(t.Context(), ui.FrameInput(time.Unix(100, 0), "test"))
	if err != nil {
		t.Fatal(err)
	}
	if err := ui.Frame.Write(io.Discard, frame, ui.Width, true); err != nil {
		t.Fatal(err)
	}
}

func TestUISnapshotFollowUps(t *testing.T) {
	for _, width := range []int{90, 26} {
		t.Run(fmt.Sprint(width), func(t *testing.T) {
			ui := followUpTerminal(width)
			paintFollowUps(t, ui)
			uisnapshot.AssertTerminal(t, fmt.Sprintf("testdata/snapshots/follow-ups-%d.txt", width), ui.Frame.Rows, width)
		})
	}
}

func TestFollowUpDispatch(t *testing.T) {
	for _, width := range []int{90, 26} {
		t.Run(fmt.Sprint(width), func(t *testing.T) {
			ui := followUpTerminal(width)
			actions := ui.Main.session.FollowUps
			actions[0].Text = "查看日誌"
			paintFollowUps(t, ui)
			press := func(raw string, want sessionpresentation.FollowUp) {
				t.Helper()
				var effects []InputEffect
				in := ui.FrameInput(time.Unix(100, 0), "test")
				for _, b := range []byte(raw) {
					for effect := range in.Dispatch(&ui.Interaction, ui.Decoder.Feed(b, in.Now)) {
						effects = append(effects, effect)
					}
				}
				if len(effects) != 1 || effects[0].FollowUp == nil || *effects[0].FollowUp != want || effects[0].Main != nil {
					t.Fatalf("input %q: got %+v, want only %+v", raw, effects, want)
				}
			}
			for i, key := range []string{"\x1bOP", "\x1bOQ", "\x1bOR"} {
				press(key, actions[i])
			}
			for i, label := range []string{"日誌", "failed health check", "deployment"} {
				for y, row := range ui.Frame.Rows {
					if before, _, found := strings.Cut(ansi.Strip(row), label); found {
						x := ansi.StringWidth(before + label)
						press(fmt.Sprintf("\x1b[<0;%d;%dM\x1b[<0;%d;%dm", x, y+1, x, y+1), actions[i])
						break
					}
					if y == len(ui.Frame.Rows)-1 {
						t.Fatalf("missing %q in frame", label)
					}
				}
			}
		})
	}
}

func TestFollowUpRequiresVisibleCurrentReply(t *testing.T) {
	ui := followUpTerminal(26)
	in := func() FrameInput { return ui.FrameInput(time.Unix(100, 0), "test") }
	want := func(turn string) {
		t.Helper()
		got := ""
		for effect := range in().Dispatch(&ui.Interaction, Input{Kind: KeyInput, Text: "\x1bOP"}) {
			if effect.FollowUp != nil {
				got = effect.FollowUp.Turn
			}
		}
		if got != turn {
			t.Fatalf("F1 selected turn %q, want %q", got, turn)
		}
	}
	v := ui.Main.session
	paintFollowUps(t, ui)
	want("one")

	v.FollowUps = []sessionpresentation.FollowUp{{Thread: "main", Turn: "two", Text: "Inspect logs"}}
	ui.Main.Update(v)
	want("") // The label is identical but now points to a different reply.
	paintFollowUps(t, ui)
	want("two")

	v.Menu = &sessionpresentation.MenuView{Kind: sessionpresentation.MenuCompletion}
	ui.Main.Update(v)
	want("")
	v.Menu = nil
	v.Questions.Count = 1
	ui.Main.Update(v)
	paintFollowUps(t, ui)
	want("")
	v.Questions.Count = 0
	ui.Main.Update(v)
	want("")
	paintFollowUps(t, ui)
	want("two")

	ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
		Seq: 2, Agent: "Main", Kind: "text", ItemComplete: true, Text: strings.Join(numberedLines(20), "\n"),
	}}}, activityui.Display{Caller: "/root"})
	paintFollowUps(t, ui)
	for range in().Dispatch(&ui.Interaction, Input{Kind: MouseInput, Text: "\x1b[<64;2;2M"}) {
	}
	want("")
	paintFollowUps(t, ui)
	if text := ansi.Strip(strings.Join(ui.Frame.Rows, "\n")); strings.Contains(text, "[F1]") || !strings.Contains(text, "Back to bottom") {
		t.Fatalf("follow-ups displaced scroll navigation:\n%s", text)
	}
	for range in().Dispatch(&ui.Interaction, Input{Kind: KeyInput, Text: "\x1b"}) {
	}
	paintFollowUps(t, ui)
	want("two")

	ui.Height = 4
	want("")
	paintFollowUps(t, ui)
	want("")
}

func TestFollowUpWrappedCells(t *testing.T) {
	ui := followUpTerminal(20)
	v := ui.Main.session
	v.FollowUps = []sessionpresentation.FollowUp{{Thread: "main", Turn: "one", Text: "Inspect logs --"}}
	ui.Main.Update(v)
	paintFollowUps(t, ui)
	if output := ansi.Strip(strings.Join(ui.Frame.Rows, "\n")); !strings.Contains(output, "[F1] Inspect logs") || !strings.Contains(output, "--") {
		t.Fatalf("incomplete action:\n%s", output)
	}
	for _, row := range ui.Frame.Rows {
		if ansi.StringWidth(row) > ui.Width {
			t.Fatalf("row extends past the terminal: %q", ansi.Strip(row))
		}
	}
}
