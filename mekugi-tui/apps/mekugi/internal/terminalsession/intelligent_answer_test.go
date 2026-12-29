package terminalsession

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"os"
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

func intelligentAnswer(t *testing.T) string {
	t.Helper()
	raw, err := os.ReadFile("../../../../../testdata/intelligent-ui.json")
	if err != nil {
		t.Fatal(err)
	}
	var specimen struct {
		View jsontext.Value `json:"view"`
	}
	if err := json.Unmarshal(raw, &specimen); err != nil {
		t.Fatal(err)
	}
	if err := specimen.View.Compact(); err != nil {
		t.Fatal(err)
	}
	return "The slower checks are below.\n\n```mekugi-view\n" + string(specimen.View) + "\n```"
}

func answerTerminal() *Attachment {
	ui := Views{}.NewAttachment(diffrender.DarkTheme)
	ui.Transcript.Painter.Theme = ui.Theme
	ui.Width, ui.Height = 84, 26
	main := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	view := sessionpresentation.View{Main: main, Displayed: main, Input: main}
	view.Draft.Draft.Text = "Keep this draft"
	ui.Main.Update(view)
	return ui
}

func paintAnswer(t *testing.T, ui *Attachment) string {
	t.Helper()
	frame, err := ui.Frame.Render(t.Context(), ui.FrameInput(time.Unix(100, 0), "test"))
	if err != nil {
		t.Fatal(err)
	}
	if err := ui.Frame.Write(io.Discard, frame, ui.Width, true); err != nil {
		t.Fatal(err)
	}
	return ansi.Strip(strings.Join(ui.Frame.Rows, "\n"))
}

func localAnswerKeys(t *testing.T, ui *Attachment, keys string) {
	t.Helper()
	in := ui.FrameInput(time.Unix(100, 0), "test")
	for _, b := range []byte(keys) {
		for effect := range in.Dispatch(&ui.Interaction, ui.Decoder.Feed(b, in.Now)) {
			t.Fatalf("answer input %q escaped to the host: %+v", keys, effect)
		}
	}
}

func TestUISnapshotIntelligentAnswer(t *testing.T) {
	ui := answerTerminal()
	ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
		Seq: 1, Agent: "Main", Kind: "text", Text: intelligentAnswer(t) + "\n\nAdjust the threshold to filter the table.",
	}}}, activityui.Display{Caller: "/root"})
	paintAnswer(t, ui)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/intelligent-answer.txt", ui.Frame.Rows, ui.Width)
	localAnswerKeys(t, ui, "\x1bi\x1b[C")
	paintAnswer(t, ui)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/intelligent-answer-focused.txt", ui.Frame.Rows, ui.Width)
}

func TestIntelligentAnswerStreaming(t *testing.T) {
	ui := answerTerminal()
	answer := intelligentAnswer(t)
	update := func(text string, revision uint64, running bool) string {
		ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
			Seq: 1, Agent: "Main", Kind: "text", Text: text, Running: running, Revision: revision,
		}}}, activityui.Display{Caller: "/root"})
		return paintAnswer(t, ui)
	}
	if got := update(strings.TrimSuffix(answer, "```"), 1, true); strings.Contains(got, "Threshold") || strings.Contains(got, "bindings") {
		t.Fatalf("incomplete view exposed frozen data:\n%s", got)
	}
	if got := update(answer, 2, true); !strings.Contains(got, "2 at or above threshold") || !strings.Contains(got, "Tests") {
		t.Fatalf("closed view not available before settlement:\n%s", got)
	}
	localAnswerKeys(t, ui, "\x1bi\x1b[C")
	ui.Width = 66
	if got := update(answer+"\n\nRetest before merging.", 3, false); !strings.Contains(got, "1 at or above threshold") || strings.Contains(got, "Tests") || !strings.Contains(got, "Retest") {
		t.Fatalf("interaction lost on settlement or reflow:\n%s", got)
	}
	frozen := ui.Transcript.FreezeTranscript()
	localAnswerKeys(t, ui, "\x1b[D\r\x1b[200~ignored\x1b[201~")
	if got := paintAnswer(t, ui); !strings.Contains(got, "2 at or above threshold") || !strings.Contains(got, "Keep this draft") {
		t.Fatalf("local update changed the composer:\n%s", got)
	}
	if got := ansi.Strip(strings.Join(frozen.Render(70, 25, time.Time{}), "\n")); !strings.Contains(got, "1 at or above threshold") {
		t.Fatalf("selection changed after live interaction:\n%s", got)
	}
	for effect := range ui.FrameInput(time.Unix(100, 0), "test").Dispatch(&ui.Interaction, Input{Kind: KeyInput, Text: "\x1b"}) {
		t.Fatalf("Esc interrupted instead of releasing focus: %+v", effect)
	}
	if ui.Transcript.AnswerFocused() {
		t.Fatal("Esc did not release focus")
	}
}

func TestIntelligentAnswerYieldsToMenu(t *testing.T) {
	ui := answerTerminal()
	ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
		Seq: 1, Agent: "Main", Kind: "text", Text: intelligentAnswer(t),
	}}}, activityui.Display{})
	paintAnswer(t, ui)
	localAnswerKeys(t, ui, "\x1bi")
	session := ui.Main.session
	session.Menu = &sessionpresentation.MenuView{ID: 1, Kind: sessionpresentation.MenuCompletion}
	ui.Main.Update(session)
	paintAnswer(t, ui)
	if ui.Transcript.AnswerFocused() {
		t.Fatal("answer retained focus behind the completion menu")
	}
	for effect := range ui.FrameInput(time.Unix(100, 0), "test").Dispatch(&ui.Interaction, Input{Kind: KeyInput, Text: "\r"}) {
		if effect.Main != nil || effect.Menu != nil {
			return
		}
	}
	t.Fatal("answer consumed Enter intended for the completion menu")
}

func TestIntelligentAnswerFocusAndIdentity(t *testing.T) {
	ui := answerTerminal()
	ui.Height = 13
	answer := intelligentAnswer(t)
	publish := func(thread string, revision uint64, text string) string {
		ui.Transcript.Update(&activity.Publication{Entries: []activity.Entry{{
			Seq: 1, Agent: "Main", Kind: "text", Text: text, Revision: revision,
		}}}, activityui.Display{Thread: thread, Caller: "/root"})
		return paintAnswer(t, ui)
	}
	body := answer + "\n" + answer + "\n" + strings.Repeat("after\n", 20)
	publish("one", 1, body)
	localAnswerKeys(t, ui, "\x1bi\x1b[C")
	if got := paintAnswer(t, ui); !strings.Contains(got, "Threshold") || !strings.Contains(got, "1 at or above threshold") {
		t.Fatalf("couldn't reveal the latest off-screen view:\n%s", got)
	}
	localAnswerKeys(t, ui, "\x1b[Z")
	if got := paintAnswer(t, ui); !strings.Contains(got, "2 at or above threshold") {
		t.Fatalf("identical blocks shared mutable state:\n%s", got)
	}
	localAnswerKeys(t, ui, "\t")
	if got := paintAnswer(t, ui); !strings.Contains(got, "1 at or above threshold") {
		t.Fatalf("Tab did not restore second control:\n%s", got)
	}
	ui.Height = 38
	if got := publish("two", 1, answer+"\n"+answer); ui.Transcript.AnswerFocused() || strings.Count(got, "2 at or above threshold") != 2 {
		t.Fatalf("thread change reused state:\n%s", got)
	}
	localAnswerKeys(t, ui, "\x1bi\x1b[C")
	renamed := strings.Replace(answer, "Threshold", "Limit", 1)
	if got := publish("two", 2, answer+"\n"+renamed); !ui.Transcript.AnswerFocused() || strings.Count(got, "1 at or above threshold") != 1 || !strings.Contains(got, "› Limit") {
		t.Fatalf("same state slot lost its value or focus:\n%s", got)
	}
	replaced := strings.NewReplacer(`"min":10`, `"limit":10`, `:"min"`, `:"limit"`).Replace(renamed)
	if got := publish("two", 3, answer+"\n"+replaced); ui.Transcript.AnswerFocused() || strings.Count(got, "2 at or above threshold") != 2 {
		t.Fatalf("unrelated state slot inherited a value or focus:\n%s", got)
	}
}
