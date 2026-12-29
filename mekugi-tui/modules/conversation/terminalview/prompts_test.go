package terminalview_test

import (
	"reflect"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestQuestionKeyViewAndDraftIsolation(t *testing.T) {
	var questions prompt.Questions
	call := &prompt.Call{ID: "ask", Thread: "main", Sync: true, Questions: []prompt.Question{{Question: "Choose?", Choices: []prompt.Option{{Label: "Yes"}}}, {Question: "Password?", IsSecret: true}}}
	questions.Calls = append(questions.Calls, call)
	questions.Open(questions.Next())
	var layout terminalview.QuestionLayout
	key := func(text string, empty bool) terminalview.PromptAction {
		view := questions.View("main")
		result := layout.Key(view, text, empty)
		if !reflect.DeepEqual(view, questions.View("main")) {
			t.Fatal("key interpretation mutated source")
		}
		if !questions.ApplyInput(result.Question) {
			t.Fatal("targeted question edit rejected")
		}
		return result.Action
	}
	if key("\t", true) != terminalview.PromptHandled || !questions.Current().Note {
		t.Fatal("synchronous option note not selected")
	}
	if key("\x1b[C", true) != terminalview.PromptCursor {
		t.Fatal("note navigation moved the question")
	}
	key("\x1b", true)
	if questions.Current().Note || key("\x1b[C", true) != terminalview.PromptNext {
		t.Fatal("note dismissal did not restore question navigation")
	}
	if key("1", true) != terminalview.PromptHandled {
		t.Fatal("ordinary option lost its numeric shortcut")
	}
	questions.Move(1)
	if key("1", true) != terminalview.PromptPass {
		t.Fatal("numeric shortcut consumed the first character of a secret")
	}
	questions.Current().Answer = []string{"secret bytes"}
	questions.Current().Outcome = "answered"
	view := questions.View("main")
	view.Call.Questions[0].Choices[0].Label = "detached"
	if call.Questions[0].Choices[0].Label != "Yes" || len(view.Call.Questions[1].Answer) != 0 {
		t.Fatal("dock view aliases choices or exposes secrets")
	}
	rows := terminalview.Questions(view, &terminalui.Painter{}, &layout, "", false, 50, 12)
	if strings.Contains(strings.Join(rows, "\n"), "secret bytes") || len(rows) > 12 {
		t.Fatal("rendered secret or exceeded dock bounds")
	}
}

func TestQuestionDockCountsOtherCallsAndNamesAsker(t *testing.T) {
	var questions prompt.Questions
	first := &prompt.Call{ID: "first", Thread: "child", Questions: []prompt.Question{{Question: "First?"}, {Question: "Second?"}}}
	questions.Calls = append(questions.Calls,
		first,
		&prompt.Call{ID: "later", Thread: "child", Questions: []prompt.Question{{Question: "Later?"}}},
		&prompt.Call{ID: "other", Thread: "main", Questions: []prompt.Question{{Question: "Elsewhere?"}}},
	)
	var layout terminalview.QuestionLayout
	if got := strings.Join(terminalview.Questions(questions.View("child"), &terminalui.Painter{}, &layout, "/root/worker", false, 60, 12), "\n"); !strings.Contains(got, "worker asks 3 questions") {
		t.Fatalf("hidden banner = %q", got)
	}
	questions.Open(first)
	questions.Current().Outcome = "answered"
	questions.Move(1)
	if got := strings.Join(terminalview.Questions(questions.View("child"), &terminalui.Painter{}, &layout, "", false, 60, 12), "\n"); !strings.Contains(got, "Question 2 of 3") {
		t.Fatalf("dock heading = %q", got)
	}
}

func TestUISnapshotApprovalChoiceFocus(t *testing.T) {
	const width = 20 // Wrap the scope of the session grant.
	approval := &prompt.Approval{
		ID: "command", Title: "Approve command", Subject: "git tag preview",
		Choices: []prompt.Choice{
			{ID: 0, Label: "Allow", Approve: true},
			{ID: 1, Label: "Allow for session", Approve: true, Session: true, Lasting: true},
			{ID: 2, Label: "Deny", Deny: true},
		},
	}
	approvals := prompt.Approvals{Pending: []*prompt.Approval{approval}}
	approvals.Show()
	var layout terminalview.ApprovalLayout
	var rows []string
	for _, theme := range []diffrender.Theme{diffrender.DarkTheme, diffrender.LightTheme, diffrender.TerminalTheme} {
		key := layout.Key(approval.View(), "\x1b[B", true)
		if !approvals.ApplyInput(key.Approval) {
			t.Fatal("could not move approval focus")
		}
		dock := terminalview.Approvals(approvals.View(), &terminalui.Painter{Theme: theme}, &layout, "", width, 12)
		rows = append(rows, dock...)
		rows = append(rows, "plain after dock")
	}
	uisnapshot.AssertTerminal(t, "testdata/snapshots/approval-choice-focus.txt", rows, width)
}

func TestApprovalKeyKeepsHostEffectsWithCaller(t *testing.T) {
	approval := &prompt.Approval{Choices: []prompt.Choice{{ID: 0, Label: "Once"}, {ID: 1, Label: "Session"}, {ID: 2, Label: "Decline", Deny: true}}}
	var layout terminalview.ApprovalLayout
	var approvals prompt.Approvals
	approvals.Pending = append(approvals.Pending, approval)
	approvals.Show()
	key := func(text string, empty bool) terminalview.PromptAction {
		view := approval.View()
		result := layout.Key(view, text, empty)
		if !reflect.DeepEqual(view, approval.View()) {
			t.Fatal("key interpretation mutated source")
		}
		if !approvals.ApplyInput(result.Approval) {
			t.Fatal("targeted approval edit rejected")
		}
		return result.Action
	}
	if key("x", true) != terminalview.PromptPass || approval.Selected != 2 {
		t.Fatal("typed reason did not select denial")
	}
	if key("1", false) != terminalview.PromptPass || approval.Selected != 2 {
		t.Fatal("digit in reason changed the offered choice")
	}
	if key("2", true) != terminalview.PromptHandled || approval.Selected != 1 || key("\r", true) != terminalview.PromptSubmit {
		t.Fatal("session approval intent lost its selected scope")
	}
	approval.Choices = []prompt.Choice{{Label: "Accept"}, {Label: "Cancel"}}
	if key("x", true) != terminalview.PromptHandled || key("\x03", true) != terminalview.PromptPass || key("\x02", true) != terminalview.PromptPass {
		t.Fatal("non-reason approval edited Main or swallowed session controls")
	}
}
