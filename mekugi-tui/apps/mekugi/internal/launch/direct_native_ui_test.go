package launch

import (
	"encoding/json/jsontext"
	"slices"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

const (
	uiHeading     = `{"kind":"Heading","children":[{"kind":"Value","props":{"value":"Circle calculator"}}]}`
	uiSlider      = `{"kind":"Slider","props":{"label":"Radius","value":{"ref":"r"},"onChange":"r","min":1,"max":10}}`
	uiInteractive = `{"type":"ui","version":1,"state":{"r":5},"nodes":[` + uiHeading + "," + uiSlider + "]}"
	uiCalculated  = `{"type":"ui","version":1,"state":{"r":5},"bindings":[["square",{"op":"*","args":[{"ref":"r"},{"ref":"r"}]}]],"nodes":[` + uiHeading + "," + uiSlider + `,
	{"kind":"Math","props":{"tex":{"op":"+","args":["A = \\pi \\cdot ",{"ref":"square"}]},"display":true}},
	{"kind":"BarChart","props":{"data":[{"label":"Radius squared","value":{"ref":"square"}},{"label":"Initial","value":25}],"x":"label","y":"value"}}]}`
	uiProse  = "The area is $A = \\pi r^2$.\n$$\nd = 2 \\times r\n$$\n"
	uiBody   = "```mekugi-view\n" + uiCalculated + "\n```"
	uiSealed = uiProse + uiBody
)

func (f *nativeParitySnapshot) answerDelta(delta string, rev, start, remove int, insert string) {
	params := map[string]any{"threadId": "thr-main", "turnId": "turn-1", "itemId": "answer", "delta": delta}
	if rev > 0 {
		params["ui"] = map[string]any{"revision": rev, "start": start, "remove": remove, "insert": insert}
	}
	f.server.send(f.t, map[string]any{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": params})
}

func (f *nativeParitySnapshot) awaitAnswer(match func(activity.Entry) bool) sessionapi.NativeEvent {
	f.t.Helper()
	return f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && slices.ContainsFunc(ev.Frame.Main.Entries, match)
	})
}

func (f *nativeParitySnapshot) answerKeys(keys ...string) {
	for _, key := range keys {
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key})
	}
}

func (f *nativeParitySnapshot) answerSnapshot(name string, ev sessionapi.NativeEvent) {
	f.t.Helper()
	const width = 78
	rows := f.rows(ev, width, 23)
	f.t.Run(name, func(t *testing.T) {
		uisnapshot.AssertTerminal(t, "testdata/snapshots/native-ui-"+name+".txt", rows, width)
	})
}

func TestUISnapshotNativeProgressiveAnswers(t *testing.T) {
	f := newNativeParitySnapshot(t)
	prev := ""
	step := func(name string, revision int, delta, view string) {
		f.answerDelta(delta, revision, 0, len(prev), view)
		ev := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == view })
		f.answerSnapshot(name, ev)
		prev = view
	}
	step("partial-heading", 1, uiProse, `{"version":1,"type":"ui","nodes":[{"kind":"Stack","children":[{"kind":"Heading","children":[{"kind":"Value","props":{"value":"Circle calcula"}}]}]}]}`)
	step("pending-slider", 2, "", `{"version":1,"type":"ui","nodes":[`+uiHeading+`,{"kind":"Pending","props":{"for":"Slider"}}]}`)
	step("active-slider", 3, "", uiInteractive)
	f.answerKeys("\x1bi", "\x1b[C")
	step("pending-chart", 4, "", strings.TrimSuffix(uiInteractive, "]}")+`,{"kind":"Pending","props":{"for":"BarChart"}}]}`)
	step("reactive-math", 5, "", uiCalculated)
	f.answerDelta(strings.TrimPrefix(uiSealed, uiProse), 0, 0, 0, "")
	sealed := f.awaitAnswer(func(e activity.Entry) bool { return e.Text == uiSealed && e.DraftView == "" })
	f.answerSnapshot("sealed", sealed)
}

func TestUISnapshotNativeAnswerRecovery(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return uiResumeResponse(7, uiInteractive)
	}
	f.server.mu.Unlock()
	f.answerDelta("", 7, 0, 0, "missing intermediate revision")
	ev := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == uiInteractive })
	f.answerSnapshot("reconnected", ev)
	f.answerKeys("\x1bi", "\x1b[C")
	recovered := "```mekugi-view\n" + uiInteractive + "\n```\n```jsx\n<Metric label=\"Area\" value={\n```"
	f.completeAnswer(map[string]any{"text": recovered})
	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-1","status":"interrupted"}}`)
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Session.Text == "Interrupted" })
	f.answerSnapshot("interrupted-fallback", ev)
}

func (f *nativeParitySnapshot) completeAnswer(item map[string]any) {
	item["type"], item["id"] = "agentMessage", "answer"
	f.server.send(f.t, map[string]any{"jsonrpc": "2.0", "method": "item/completed", "params": map[string]any{
		"threadId": "thr-main", "turnId": "turn-1", "item": item,
	}})
}

func (f *nativeParitySnapshot) asyncAnswer(question bool) sessionapi.NativeEvent {
	item := map[string]any{"delivery": "async", "text": uiSealed}
	if question {
		item["text"] = uiBody + "\n\nWhich radius?\n- Initial\n- Larger"
		item["questions"] = jsontext.Value(`[{"id":"q1","header":"Radius","question":"Which radius?","options":[{"label":"Initial"},{"label":"Larger"}]}]`)
	}
	f.completeAnswer(item)
	return f.awaitAnswer(func(e activity.Entry) bool { return e.ItemComplete && (e.Kind == "question") == question })
}

func TestUISnapshotNativeAsyncAnswers(t *testing.T) {
	for _, name := range []string{"async-message", "async-question"} {
		f := newNativeParitySnapshot(t)
		ev := f.asyncAnswer(name == "async-question")
		f.rows(ev, 78, 23)
		f.answerKeys("\x1bi", "\x1b[C")
		f.answerSnapshot(name, ev)
	}
}

func uiResumeResponse(revision int, view string) any {
	return map[string]any{"thread": map[string]any{"id": "thr-main", "cwd": "/tmp/ws", "turns": []any{map[string]any{
		"id": "turn-1", "status": "inProgress", "items": []any{map[string]any{
			"id": "answer", "type": "agentMessage", "text": "", "ui": map[string]any{"revision": revision, "view": view},
		}},
	}}}}
}

func TestNativeAnswerSplicesAndSeal(t *testing.T) {
	f := newNativeParitySnapshot(t)
	render := func(ev sessionapi.NativeEvent) string { return ansi.Strip(strings.Join(f.rows(ev, 78, 23), "\n")) }
	view := strings.Replace(uiInteractive, "Circle", "円", 1)
	f.answerDelta("", 1, 0, 0, view)
	first := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == view })
	if got := render(first); !strings.Contains(got, "円 calculator") {
		t.Fatal(got)
	}
	f.answerKeys("\x1bi", "\x1b[C")
	f.answerDelta("", 1, 0, 0, "duplicate")
	start := strings.Index(view, " calculator")
	f.answerDelta("", 2, start, len(" calculator"), " 面積")
	updated := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == strings.Replace(view, " calculator", " 面積", 1) })
	if got := render(updated); !strings.Contains(got, "円 面積") || !strings.Contains(got, "› Radius") {
		t.Fatal(got)
	}
	f.answerDelta(uiSealed, 1, 0, 0, uiInteractive)
	both := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == uiInteractive && e.Text == uiSealed })
	if got := render(both); strings.Count(got, "Circle calculator") != 2 || !strings.Contains(got, "A = π · 36") || !strings.Contains(got, "A = π r²") || !strings.Contains(got, "d = 2 × r") {
		t.Fatal(got)
	}
	f.completeAnswer(map[string]any{"text": uiSealed})
	done := f.awaitAnswer(func(e activity.Entry) bool { return e.ItemComplete && e.DraftView == "" })
	if got := render(done); strings.Count(got, "Circle calculator") != 1 || !strings.Contains(got, "› Radius") || !strings.Contains(got, "A = π · 36") {
		t.Fatal(got)
	}
}

func TestNativeInteractiveQuestionRequiresExplicitAnswer(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.asyncAnswer(true)
	f.rows(ev, 78, 23)
	f.answerKeys("\x1bi", "\x1b[C", "\r")
	got := ansi.Strip(strings.Join(f.rows(ev, 78, 23), "\n"))
	if strings.Count(got, "Circle calculator") != 1 || !strings.Contains(got, "A = π · 36") || !strings.Contains(got, "Which radius?") || strings.Contains(got, "mekugi-view") {
		t.Fatal(got)
	}
	if slices.ContainsFunc(f.client.calls, func(c *nativeClientCall) bool { return c.operation.Answers != nil }) {
		t.Fatal("control submitted the question")
	}
	f.answerKeys("\x1b")
	if f.client.renderer.terminal.Transcript.AnswerFocused() {
		t.Fatal("Esc did not release the question body")
	}
}

func TestNativeAnswerRejectsInvalidPatch(t *testing.T) {
	for _, bad := range []directUIPatch{
		{Revision: 2, Start: 2}, {Revision: 2, Start: 1, Remove: 2},
		{Revision: 2, Start: -1}, {Revision: 2, Start: 1, Remove: -1},
		{Revision: 2, Start: 8}, {Revision: 2, Start: 1, Remove: 5},
		{Revision: 2, Insert: strings.Repeat("x", 65536)}, {Revision: 3},
	} {
		tail := directUITail{View: "a円b", Revision: 1}
		if tail.splice(&bad) || tail.Revision != 1 || tail.View != "a円b" {
			t.Fatalf("bad patch changed state: %+v", tail)
		}
	}
}

func (f *nativeParitySnapshot) resumeAnswer(response any) {
	f.t.Helper()
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any { return response }
	old := f.server.conn
	f.server.mu.Unlock()
	_ = old.CloseNow()
	next, err := f.conn.Reconnect(f.ctx)
	if err != nil {
		f.t.Fatal(err)
	}
	f.t.Cleanup(func() { next.Close() })
	f.conn = next.(*directNativeConnection)
	reconnected := f.client.clientForConnection(next)
	f.client.connection, f.client.renderer = next, reconnected.renderer
}

func TestNativeReconnectAnswerDraft(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.resumeAnswer(uiResumeResponse(5, uiInteractive))
	ev := f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == uiInteractive && e.Restored && e.Live })
	if got := ansi.Strip(strings.Join(f.rows(ev, 78, 23), "\n")); !strings.Contains(got, "Circle calculator") {
		t.Fatal(got)
	}
	f.answerKeys("\x1bi", "\x1b[C")
	f.answerDelta("", 6, 0, len(uiInteractive), uiCalculated)
	ev = f.awaitAnswer(func(e activity.Entry) bool { return e.DraftView == uiCalculated })
	if got := ansi.Strip(strings.Join(f.rows(ev, 78, 23), "\n")); !strings.Contains(got, "A = π · 36") {
		t.Fatal(got)
	}
}
