package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
)

func TestDirectNativeTerminalPrediction(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	requests := make(chan jsontext.Value, 8)
	replies := make(chan string)
	server.mu.Lock()
	server.overrides["thread/start"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws"},"modelProvider":"openai"}`)
	}
	server.overrides["thread/prediction/request"] = func(params jsontext.Value) any {
		requests <- params
		select {
		case text := <-replies:
			return map[string]string{"text": text}
		case <-ctx.Done():
			return mockRPCError("prediction timed out")
		}
	}
	server.mu.Unlock()
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()

	views := terminalsession.Views{ChildReplySummary: false}
	terminal := views.NewAttachment(diffrender.DarkTheme)
	t.Cleanup(func() { _ = terminal.Diff.Close() })
	terminal.Width, terminal.Height = 88, 20
	client := &nativeClient{connection: conn, renderer: nativeClientRenderer{terminal: terminal, views: views}}
	client.notifications.focused = true
	accept := func(match func(sessionapi.NativeEvent) bool) {
		t.Helper()
		client.accept(awaitDirectEvent(t, conn, match))
	}
	accept(func(event sessionapi.NativeEvent) bool { return event.Frame.View.Main.ID == "thr-main" })
	client.calls = nil

	finish := func(thread, turn string) {
		t.Helper()
		server.send(t, map[string]any{"jsonrpc": "2.0", "method": "turn/completed", "params": map[string]any{
			"threadId": thread, "turn": map[string]string{"id": turn, "status": "completed"},
		}})
	}
	request := func(turn string) {
		t.Helper()
		if client.event.Frame.Facts.PredictionTurn != turn {
			accept(func(event sessionapi.NativeEvent) bool { return event.Frame.Facts.PredictionTurn == turn })
		}
		client.acquirePrediction()
		select {
		case params := <-requests:
			var got map[string]any
			if err := json.Unmarshal(params, &got); err != nil || got["automatic"] != true || got["threadId"] != "thr-main" || got["sourceTurnId"] != turn {
				t.Fatalf("request used the wrong source: %s (%v)", params, err)
			}
		case <-ctx.Done():
			t.Fatalf("no native request for %s: %v", turn, ctx.Err())
		}
	}
	reply := func(text string) {
		t.Helper()
		select {
		case replies <- text:
		case <-ctx.Done():
			t.Fatal(ctx.Err())
		}
	}
	result := func(text string) {
		t.Helper()
		reply(text)
		accept(func(event sessionapi.NativeEvent) bool {
			return event.Frame.View.Draft.Prediction == strings.TrimSpace(text)
		})
	}
	const suggestion = "Show the relevant tests"

	finish("thr-worker", "foreign")
	finish("thr-main", "turn-1")
	request("turn-1")
	result(" " + suggestion + " ")
	rendered, err := terminal.Frame.Render(ctx, terminal.FrameInput(time.Now(), "test"))
	if err != nil {
		t.Fatal(err)
	}
	if rows := ansi.Strip(strings.Join(rendered.Rows, "\n")); !strings.Contains(rows, suggestion) {
		t.Fatalf("native suggestion %q did not reach the painted composer:\n%s", client.renderer.frame.View.Draft.Prediction, rows)
	}
	if err := terminal.Frame.Write(io.Discard, rendered, terminal.Width, terminal.Faint); err != nil {
		t.Fatal(err)
	}
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "a"})
	if got := client.renderer.frame.View.Draft.Prediction; got != "" {
		t.Fatalf("typing should hide the active prediction: %q", got)
	}
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x7f"})
	if got := client.renderer.frame.View.Draft.Prediction; got != suggestion {
		t.Fatalf("backspacing to empty should restore the prediction: got %q, want %q", got, suggestion)
	}
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\t"})
	if got := client.editor("main").Text; got != suggestion || len(client.calls) != 0 {
		t.Fatalf("Tab should edit locally without a submission: draft=%q, calls=%d", got, len(client.calls))
	}
	if got := client.renderer.frame.View.Draft.Prediction; got != "" {
		t.Fatalf("accepting the prediction should hide ghost text while draft is non-empty: %q", got)
	}

	client.editor("main").Take()
	finish("thr-main", "turn-2")
	request("turn-2")
	client.editor("main").InsertText("private draft")
	result("Arrived after typing")
	if got := client.renderer.frame.View.Draft.Prediction; got != "" {
		t.Fatalf("a non-empty draft should hide a late suggestion: %q", got)
	}
	client.editor("main").Take()
	client.refresh(time.Now())
	if got := client.renderer.frame.View.Draft.Prediction; got != "Arrived after typing" {
		t.Fatalf("clearing the draft without sending should show the preserved suggestion: got %q", got)
	}
	shellDraft := client.editor("main")
	shellDraft.InsertText("!echo ok")
	if _, err := conn.Send(ctx, client.event.Target(), sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Thread: "thr-main", Operation: sessionpresentation.SubmitComposer},
			Draft:  shellDraft.Take(),
		},
	}); err != nil {
		t.Fatal(err)
	}
	accept(func(event sessionapi.NativeEvent) bool { return event.Frame.View.Draft.Prediction == "" })
	if got := client.renderer.frame.View.Draft.Prediction; got != "" {
		t.Fatalf("submitting a shell command should clear the prediction: %q", got)
	}
	finish("thr-main", "turn-2b")
	request("turn-2b")
	result("Ready before toggle")

	command := func(text string) error {
		_, err := conn.Send(ctx, client.event.Target(), sessionapi.NativeOperation{Command: &text})
		return err
	}
	if err := command("/predictions off"); err == nil {
		t.Fatal("arguments to the bare toggle were accepted")
	}
	toggle := func(label string) {
		t.Helper()
		if err := command("/predictions"); err != nil {
			t.Fatal(err)
		}
		accept(func(event sessionapi.NativeEvent) bool { return event.Frame.View.Status.Feedback.Text == label })
	}
	toggle("Predictions disabled")
	client.acquirePrediction()
	if !terminal.Main.PredictionsDisabled || client.renderer.frame.View.Draft.Prediction != "" || client.event.Frame.Facts.PredictionTurn != "" {
		t.Fatal("the disabled toggle left a prediction visible or eligible")
	}
	toggle("Predictions enabled")
	request("turn-2b")
	result("Restored on re-enable")
	if got := client.renderer.frame.View.Draft.Prediction; got != "Restored on re-enable" {
		t.Fatalf("the enabled toggle did not restore suggestions: %q", got)
	}

	finish("thr-main", "turn-3")
	request("turn-3")
	conn.wire.mu.Lock()
	inFlight := make([]string, 0, len(conn.wire.pending))
	for key := range conn.wire.pending {
		inFlight = append(inFlight, key)
	}
	conn.wire.mu.Unlock()
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "turn/started", "params": map[string]any{
		"threadId": "thr-main", "turn": map[string]string{"id": "turn-4", "status": "inProgress"},
	}})
	accept(func(event sessionapi.NativeEvent) bool { return event.Frame.Facts.Busy })
	for deadline := time.Now().Add(2 * time.Second); ; time.Sleep(5 * time.Millisecond) {
		conn.wire.mu.Lock()
		remaining := 0
		for _, key := range inFlight {
			if _, ok := conn.wire.pending[key]; ok {
				remaining++
			}
		}
		conn.wire.mu.Unlock()
		if remaining < len(inFlight) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("in-flight prediction did not observe cancellation before reply")
		}
	}
	reply("The old turn's prediction")
	for deadline := time.Now().Add(2 * time.Second); ; time.Sleep(10 * time.Millisecond) {
		server.mu.Lock()
		canceled := len(server.params["thread/sample/cancel"]) > 0
		server.mu.Unlock()
		if canceled {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("turn/started did not send thread/sample/cancel for in-flight prediction")
		}
	}
	finish("thr-main", "turn-4")
	request("turn-4")
	if got := client.renderer.frame.View.Draft.Prediction; got != "" {
		t.Fatalf("the new turn inherited an older suggestion: %q", got)
	}
	result("The new turn's prediction")

	// ArrowRight on an empty composer accepts the active prediction (just like Tab).
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[C"})
	if got := client.editor("main").Text; got != "The new turn's prediction" {
		t.Fatalf("ArrowRight did not accept prediction: got %q, want %q", got, "The new turn's prediction")
	}
	client.editor("main").Take()

	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "account/updated", "params": map[string]string{
		"authMode": "apikey",
	}})
	accept(func(event sessionapi.NativeEvent) bool {
		return event.Frame.Facts.PredictionTurn == "turn-4" && event.Frame.View.Draft.Prediction == ""
	})
	request("turn-4")
	accept(func(event sessionapi.NativeEvent) bool { return event.Frame.Facts.PredictionTurn == "" })
	reply("")

	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "account/updated", "params": map[string]string{
		"authMode": "chatgpt",
	}})
	request("turn-4")
	result("Prediction after signing in")
	server.mu.Lock()
	reads := len(server.params["account/read"])
	server.mu.Unlock()
	if reads != 0 {
		t.Fatalf("read account %d times for multiple predictions, want none", reads)
	}
}
