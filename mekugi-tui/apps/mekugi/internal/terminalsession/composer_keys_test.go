package terminalsession

import (
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversationmodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

func TestComposerKeyReturnsVersionedIntentAndKeepsSecretsLocal(t *testing.T) {
	var main Main
	var prompts Prompts
	view := sessionpresentation.View{Version: sessionpresentation.Version{Attachment: 3, Revision: 7}, Draft: conversationmodel.DraftView{Revision: 4, Available: true, Draft: composer.Draft{Text: "draft"}}}
	main.Update(view)
	transcript := activityui.NewView()
	edit := main.ComposerKey("x", &prompts, transcript)
	if edit.Editor.Version != view.Version || edit.Editor.Target.Revision != 4 || edit.Editor.Action.Kind != composer.InsertAction || edit.Editor.Action.Text != "x" {
		t.Fatalf("editor intent: %+v", edit)
	}
	command := main.ComposerKey("\t", &prompts, transcript)
	if command.Command.Operation != sessionpresentation.QueueComposer || command.Command.Version != view.Version || command.Command.Target != edit.Editor.Target {
		t.Fatalf("composer intent: %+v", command)
	}
	call := &prompt.Call{ID: "secret", Thread: "main", Questions: []prompt.Question{{IsSecret: true}}}
	var questions prompt.Questions
	questions.Calls = append(questions.Calls, call)
	questions.Open(call)
	view.Questions = questions.View("main")
	view.PromptDraft = conversationmodel.PromptDraftView{Call: "secret", Question: view.Questions.Call.Questions[0].ID}
	view.Draft = conversationmodel.DraftView{}
	main.Update(view)
	secret := main.ComposerKey("private", &prompts, transcript)
	if secret.Editor.Action.Kind != composer.NoAction || secret.Editor.Action.Text != "" || secret.Command.Operation != sessionpresentation.NoComposerOperation || !secret.Changed || prompts.Secret.Text != "private" {
		t.Fatal("secret text crossed the terminal editor boundary")
	}
	main.ComposerKey("\x1a", &prompts, transcript)
	if prompts.Secret.Text != "" {
		t.Fatal("secret undo did not stay local")
	}
}

func TestDockedShellEditing(t *testing.T) {
	main := Main{ComposerWidth: 4}
	var editor composer.Editor
	var view sessionpresentation.View
	press := func(key string) {
		t.Helper()
		view.Draft.Draft = editor.Editable()
		view.Status.ShellMode = conversationmodel.ShellDraftMode(editor.Text, false)
		main.Update(view)
		action := main.ComposerKey(key, nil, nil).Editor.Action
		if _, err := editor.Apply(action); err != nil {
			t.Fatal(err)
		}
	}
	press("!")
	press("abcd界")
	press("\x1b[A")
	if editor.Cursor() != len("!ab") {
		t.Fatalf("up from wrapped command at byte %d", editor.Cursor())
	}
	press("\x1b[H")
	press("\x1b[D")
	press("echo ")
	if editor.Text != "!echo abcd界" {
		t.Fatalf("insert at command start: %q", editor.Text)
	}
	press("\x1b[H")
	press("\x7f")
	if editor.Text != "echo abcd界" || editor.Cursor() != 0 {
		t.Fatalf("backspace at command start: %+v", editor.Draft)
	}
}

func TestComposerKeyArrowRightAcceptsPredictionOnlyWhenEmpty(t *testing.T) {
	var (
		main       Main
		prompts    Prompts
		transcript = activityui.NewView()
	)
	view := sessionpresentation.View{
		Version: sessionpresentation.Version{Attachment: 1, Revision: 2},
		Draft: conversationmodel.DraftView{
			Revision: 1, Available: true, Prediction: "Run the unit tests",
		},
	}
	main.Update(view)
	if right := main.ComposerKey("\x1b[C", &prompts, transcript); right.Command.Operation != sessionpresentation.AcceptPrediction {
		t.Fatalf("ArrowRight on empty composer should accept prediction: %+v", right)
	}
	if enter := main.ComposerKey("\r", &prompts, transcript); enter.Command.Operation != sessionpresentation.SubmitComposer {
		t.Fatalf("Enter should still submit rather than accept prediction: %+v", enter)
	}
	view.Draft.Draft = composer.Draft{Text: "hi"}
	main.Update(view)
	if rightNonEmpty := main.ComposerKey("\x1b[C", &prompts, transcript); rightNonEmpty.Command.Operation != sessionpresentation.NoComposerOperation || rightNonEmpty.Editor.Action.Kind != composer.MoveAction {
		t.Fatalf("ArrowRight on non-empty composer should move cursor: %+v", rightNonEmpty)
	}
}
