package terminalsession

import (
	"context"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	activitypresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	previewview "github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/terminalview"
)

func TestPrefixResizeRepeat(t *testing.T) {
	var state Interaction
	in := FrameInput{Main: &Main{}, Transcript: activityui.NewView(), Shell: &Shell{Split: 60}, Width: 140, Now: time.Unix(100, 0)}
	// Feed the same fragmented escape sequences as live terminal input.
	feed := func(keys string, wantSplit int, wantKeys string) {
		t.Helper()
		var gotKeys string
		for _, b := range []byte(keys) {
			for effect := range in.Dispatch(&state, state.Decoder.Feed(b, in.Now)) {
				if effect.Main != nil {
					gotKeys += effect.Main.key
				}
			}
		}
		if in.Shell.Split != wantSplit || gotKeys != wantKeys {
			t.Fatalf("input %q: split=%d, keys=%q; want %d, %q", keys, in.Shell.Split, gotKeys, wantSplit, wantKeys)
		}
	}
	feed("\x02\x1b[C", 63, "")
	feed("\x1b]10;rgb:ff/ff/ff\a\x1b[I", 63, "") // Terminal replies leave repeats intact.
	in.Now = in.Now.Add(400 * time.Millisecond)
	feed("\x1b[C", 66, "")
	in.Now = in.Now.Add(400 * time.Millisecond) // Repeat renews the deadline.
	feed("\x1b[D", 63, "")
	in.Now = in.Now.Add(500 * time.Millisecond)
	feed("\x1b[D", 63, "\x1b[D") // Expired arrows retain their normal action.
	feed("\x02\x1b[Cx\x1b[D", 66, "x\x1b[D")
	feed("\x02\x1b[C\x1b[A\x1b[D", 69, "\x1b[A\x1b[D")
	feed("\x02h\x1b[C", 66, "\x1b[C") // Existing non-arrow prefix commands are single-shot.
	feed("\x02\x1b[C\x02\x02\x1b[D", 69, "\x02\x1b[D")
	feed("\x02\x1b[5~\x1b[C", 69, "\x1b[C")
}

func TestDecoderInterruptedReplyDispatch(t *testing.T) {
	for _, reset := range []string{"\x03", "\x18", "\x1a", "\x1b[D"} {
		var state Interaction
		in := FrameInput{Main: &Main{}, Transcript: activityui.NewView(), Shell: &Shell{}, Now: time.Unix(1, 0)}
		keys := ""
		for _, b := range []byte("\x1b]11;rgb:ffff" + reset + "text") {
			for effect := range in.Dispatch(&state, state.Decoder.Feed(b, in.Now)) {
				if effect.Main != nil {
					keys += effect.Main.key
				}
			}
		}
		if keys != reset+"text" || state.Decoder.Pending() || state.Decoder.Pasting() {
			t.Fatalf("reset %q: dispatched %q", reset, keys)
		}
	}
}

func TestPrefixResizeRepeatCancellation(t *testing.T) {
	for _, stop := range []string{"paste", "pointer", "focus loss", "dialog", "escape", "pane"} {
		t.Run(stop, func(t *testing.T) {
			var state Interaction
			in := FrameInput{Main: &Main{}, Prompts: &Prompts{}, Transcript: activityui.NewView(), Shell: &Shell{Split: 60}, Width: 140, Now: time.Unix(100, 0)}
			dispatch := func(event Input) {
				for range in.Dispatch(&state, event) {
				}
			}
			dispatch(Input{KeyInput, "\x02"})
			dispatch(Input{KeyInput, "\x1b[C"})
			switch stop {
			case "paste":
				dispatch(Input{Kind: PasteStart})
			case "pointer":
				dispatch(Input{Kind: MouseInput})
			case "focus loss":
				dispatch(Input{FocusInput, "\x1b[O"})
			case "dialog":
				in.Dialog = &ContentDialog{}
				dispatch(Input{})
				in.Dialog = nil
			case "escape":
				dispatch(Input{Kind: KeyInput, Text: "\x1b"})
			case "pane":
				in.selectPane(&state, 0, func(InputEffect) bool { return true })
			}
			keys := 0
			for effect := range in.Dispatch(&state, Input{KeyInput, "\x1b[C"}) {
				if effect.Main != nil && effect.Main.key == "\x1b[C" {
					keys++
				}
			}
			if in.Shell.Split != 63 || keys != 1 {
				t.Fatalf("resize window survived %s: split=%d, normal arrows=%d", stop, in.Shell.Split, keys)
			}
		})
	}
}

func TestOuterInputContinuesAfterDisplayPublication(t *testing.T) {
	var main Main
	v := sessionpresentation.View{Version: sessionpresentation.Version{Attachment: 4, Revision: 1}, Main: sessionpresentation.Thread{ID: "main"}, Displayed: sessionpresentation.Thread{ID: "child"}, ReadOnly: sessionpresentation.ChildDisplayed}
	main.Update(v)
	state := Interaction{Prefix: true}
	in := FrameInput{Main: &main, Shell: &Shell{}}
	steps := 0
	for effect := range in.Dispatch(&state, Input{Kind: KeyInput, Text: "q"}) {
		steps++
		switch steps {
		case 1:
			if effect.Display == nil || effect.Display.Version != v.Version || effect.Display.Thread != v.Main {
				t.Fatalf("missing original display target: %+v", effect)
			}
			v.Version.Revision++
			v.Displayed, v.ReadOnly = v.Main, sessionpresentation.Editable
			main.Update(v)
		case 2:
			if effect.PendingPrompt == nil || effect.PendingPrompt.Version != v.Version || !effect.PendingPrompt.ApprovalsFirst {
				t.Fatalf("prompt opening did not use settled display: %+v", effect)
			}
		default:
			t.Fatal("input escaped the pending-prompt action")
		}
	}
	if steps != 2 || state.Prefix {
		t.Fatal("prefix or continuation remained pending")
	}
}

func TestOuterReferenceRetainsSelectionOnRejectedEffect(t *testing.T) {
	var main Main
	main.Update(sessionpresentation.View{Version: sessionpresentation.Version{Attachment: 3}})
	selection := NewSelection(Surface{Rect: Rect{0, 0, 8, 1}, Rows: []string{"retained"}}, 0, 0)
	selection.Move(7, 0, true)
	state := Interaction{Selection: &SourceSelection{Selection: selection, Mention: "message"}}
	in := FrameInput{Main: &main, Shell: &Shell{}}
	in.send(&state, "r", func(effect InputEffect) bool {
		if effect.Reference == nil || effect.Reference.Text != "retained" {
			t.Fatalf("wrong reference: %+v", effect)
		}
		return false // Application rejects admission, consuming the input.
	})
	if state.Selection == nil || state.Selection.Text() != "retained" {
		t.Fatal("rejected Reference lost its frozen source")
	}
}

func TestOuterEscapeUsesPublishedInterruptionAdmission(t *testing.T) {
	var main Main
	v := sessionpresentation.View{Version: sessionpresentation.Version{Attachment: 3}, InterruptAvailable: true}
	main.Update(v)
	view := activityui.NewView()
	in := FrameInput{Main: &main, Prompts: &Prompts{}, Transcript: view, Shell: &Shell{}}
	interrupts := 0
	in.send(&Interaction{}, "\x1b", func(effect InputEffect) bool {
		if effect.Interrupt != nil {
			interrupts++
			if effect.Interrupt.Version != v.Version {
				t.Fatal("interrupt target lost its publication")
			}
		}
		return true
	})
	if interrupts != 1 {
		t.Fatal("empty visible queues suppressed admitted interruption")
	}
}

func TestOuterEscapeDisplayedSide(t *testing.T) {
	for _, kind := range []string{"active", "locked", "idle"} {
		t.Run(kind, func(t *testing.T) {
			var main Main
			v := sessionpresentation.View{Side: &sessionpresentation.SideToken{Key: "side", ID: 1}, SideThread: sessionpresentation.Thread{ID: "side"}}
			if kind == "active" || kind == "locked" {
				v.InterruptAvailable = true
				v.Interrupt.Thread = "side"
			}
			main.Update(v)
			main.InterruptLocked = kind == "locked"
			in := FrameInput{Main: &main, Prompts: &Prompts{}, Transcript: activityui.NewView(), Shell: &Shell{}}
			seen := false
			in.send(&Interaction{}, "\x1b", func(effect InputEffect) bool {
				if effect.Menu != nil {
					return true
				}
				seen = true
				switch kind {
				case "active":
					if effect.Interrupt == nil || effect.Side != nil {
						t.Fatal("active side closed instead of interrupting")
					}
				case "locked":
					if !effect.Locked || effect.Interrupt != nil || effect.Side != nil {
						t.Fatal("locked side accepted Escape")
					}
				default:
					if effect.Side == nil || effect.Interrupt != nil {
						t.Fatal("idle side lost Escape close")
					}
				}
				return true
			})
			if !seen {
				t.Fatal("Escape produced no effect")
			}
		})
	}
}

func TestMalformedMouseCannotChangePane(t *testing.T) {
	for _, final := range []byte{'M', 'm', 'X', 'H'} {
		t.Run(string(final), func(t *testing.T) {
			var state Interaction
			shell := &Shell{RosterLabel: "Agents"}
			shell.Targets = []StatTarget{{Rect{X: 0, Y: 0, W: 10, H: 1}, StatRoster}}
			in := FrameInput{Shell: shell, Now: time.Unix(1, 0)}
			for _, b := range append([]byte("\x1b[<0;1;1"), final) {
				for range in.Dispatch(&state, state.Decoder.Feed(b, in.Now)) {
				}
			}
			wantFocus := 0
			if final == 'M' {
				wantFocus = 3
			}
			if shell.Focus != wantFocus {
				t.Fatalf("final %q changed pane focus to %d, want %d", final, shell.Focus, wantFocus)
			}
		})
	}
}

func TestClickRunningAgentCountOpensRoster(t *testing.T) {
	in := FrameInput{
		Main: &Main{}, Shell: &Shell{RosterLabel: "Agents"}, Prompts: &Prompts{},
		Transcript: activityui.NewView(), Agents: activityui.NewView(), Live: &previewview.PreviewPane{},
		Width: 86, Height: 20, Now: time.Unix(100, 0),
	}
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	in.Main.Update(sessionpresentation.View{Main: thread, Displayed: thread, Status: sessionpresentation.MainStatus{Processes: 2}})
	in.Agents.UpdateRoster(&activitypresentation.Publication{Roster: []activitypresentation.AgentRow{
		{Agent: activitypresentation.Agent{AgentFacts: activitypresentation.AgentFacts{Name: "/root/worker"}, Status: "responding"}},
	}})
	var frame Frame
	render := func() []string {
		t.Helper()
		f, err := frame.Render(context.Background(), in)
		if err != nil {
			t.Fatal(err)
		}
		return f.Rows
	}
	for y, row := range render() {
		line := ansi.Strip(row)
		if before, _, ok := strings.Cut(line, "1 running agent"); ok {
			if !strings.Contains(before, "2 running processes") {
				t.Fatalf("missing neighboring count: %q", line)
			}
			var state Interaction
			for _, b := range []byte(fmt.Sprintf("\x1b[<0;%d;%dM", ansi.StringWidth(before)+1, y+1)) {
				for range in.Dispatch(&state, state.Decoder.Feed(b, in.Now)) {
				}
			}
			got := ansi.Strip(strings.Join(render(), "\n"))
			if in.Shell.Layout.Roster.H == 0 || !strings.Contains(got, "worker") {
				t.Fatalf("click did not show worker in roster:\n%s", got)
			}
			return
		}
	}
	t.Fatal("missing running agent count")
}
