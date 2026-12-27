package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"io"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
)

func TestDirectNativeFollowUpFrames(t *testing.T) {
	const frame = "<follow_up_actions><action>Deploy to staging</action></follow_up_actions>"
	wrap := func(raw string) string {
		return "Done.\n<follow_up_actions>" + raw + "</follow_up_actions>"
	}
	for _, text := range []string{
		frame, "Example: " + frame, "Done.\n" + frame + "\nmore", "Done.\n" + frame + "\n" + frame,
		"Example:\n```xml\n" + frame + "\n```\nDone\n" + frame,
		"Example:\n~~~xml\n" + frame, "Example:\n```\n" + frame, "Example:\n```\n" + frame + "\n```",
		wrap(""), wrap("<action> </action>"), wrap(strings.Repeat("<action>Deploy</action>", 4)),
		wrap("<action>" + strings.Repeat("🧪", 81) + "</action>"), wrap("<action>a&#10;b</action>"),
		wrap("<action>a\nb</action>"), wrap("<action>&bad;</action>"), wrap("<action>&#x110000;</action>"),
		wrap("<action target='x'>Deploy</action>"), wrap("<action><b>Deploy</b></action>"),
	} {
		if prose, choices := splitFollowUps(text, "root", "done"); prose != text || choices != nil {
			t.Errorf("promoted invalid frame: %q -> %q %+v", text, prose, choices)
		}
	}
	if prose, choices := splitFollowUps("Done.\n"+frame+" \u00a0\n", "root", "done"); prose != "Done." || len(choices) != 1 {
		t.Fatalf("lost actions before trailing whitespace: %q %+v", prose, choices)
	}
	const prefix = "Done.\n\n"
	for cut := range len(frame) + 1 {
		var rec directItemRecord
		rec.appendAgentText(prefix + frame[:cut])
		rec.appendAgentText(frame[cut:])
		if strings.TrimSpace(rec.entry.Text) != "Done." || rec.entry.Text+rec.followUpTail != prefix+frame {
			t.Fatalf("stream split at %d: %q %q", cut, rec.entry.Text, rec.followUpTail)
		}
	}
}

func TestDirectNativeFollowUpSelection(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	server.mu.Lock()
	server.overrides["turn/start"] = func(jsontext.Value) any {
		return jsontext.Value(`{"turn":{"id":"next","status":"inProgress"}}`)
	}
	server.mu.Unlock()
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID == "thr-main" })
	server.send(t, map[string]any{"method": "turn/started", "params": map[string]any{
		"threadId": "thr-main", "turn": map[string]string{"id": "source"},
	}})
	server.send(t, map[string]any{"method": "item/completed", "params": map[string]any{
		"threadId": "thr-main", "turnId": "source", "item": map[string]string{
			"type": "agentMessage", "id": "reply", "phase": "final_answer",
			"text": "Built.\n<follow_up_actions>\n<action>Deploy to staging</action>\n<action>!Inspect logs &amp; metrics</action>\n</follow_up_actions>\n",
		},
	}})
	server.send(t, map[string]any{"method": "turn/completed", "params": map[string]any{
		"threadId": "thr-main", "turn": map[string]string{"id": "source", "status": "completed"},
	}})
	event := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.View.FollowUps) == 2 })
	if event.Frame.Facts.PredictionTurn != "" {
		t.Fatal("requested prediction alongside follow-ups")
	}
	views := terminalsession.Views{}
	ui := views.NewAttachment(diffrender.DarkTheme)
	t.Cleanup(func() { _ = ui.Diff.Close() })
	ui.Width, ui.Height = 90, 20
	client := &nativeClient{connection: conn, renderer: nativeClientRenderer{terminal: ui, views: views}}
	client.notifications.focused = true
	client.accept(event)
	client.calls = nil
	client.editor("main").InsertText("my unsent draft")
	client.refresh(time.Now())
	frame, err := ui.Frame.Render(ctx, ui.FrameInput(time.Now(), "test"))
	if err != nil {
		t.Fatal(err)
	}
	rows := ansi.Strip(strings.Join(frame.Rows, "\n"))
	if strings.Contains(rows, "<follow_up_actions>") || !strings.Contains(rows, "Built.") || !strings.Contains(rows, "!Inspect logs & metrics") {
		t.Fatalf("final reply did not reach the terminal:\n%s", rows)
	}
	if err := ui.Frame.Write(io.Discard, frame, ui.Width, true); err != nil {
		t.Fatal(err)
	}
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1bOQ"})
	if len(client.calls) != 1 || client.calls[0].operation.FollowUp == nil || client.editor("main").Text != "my unsent draft" {
		t.Fatalf("F2 should submit only the follow-up and leave draft intact: calls=%v draft=%q", client.calls, client.editor("main").Text)
	}
	call := client.calls[0]
	if _, err := conn.Send(ctx, call.target, call.operation); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.Send(ctx, call.target, call.operation); !errors.Is(err, sessionpresentation.ErrStaleIntent) {
		t.Fatalf("duplicate: %v", err)
	}
	server.mu.Lock()
	defer server.mu.Unlock()
	requests := server.params["turn/start"]
	var sent struct {
		Thread   string `json:"threadId"`
		Previous string `json:"expectedPreviousTurnId"`
		Input    []struct {
			Type string `json:"type"`
			Text string `json:"text"`
		} `json:"input"`
	}
	if len(requests) != 1 || json.Unmarshal(requests[0], &sent) != nil || sent.Thread != "thr-main" || sent.Previous != "source" || len(sent.Input) != 1 || sent.Input[0].Type != "text" || sent.Input[0].Text != "!Inspect logs & metrics" || slices.Contains(server.methods, "thread/shellCommand") {
		t.Fatalf("expected one literal prompt, got %s", requests)
	}
}

func TestDirectNativeFollowUpHistory(t *testing.T) {
	const text = "Done.\n<follow_up_actions><action>Check logs</action></follow_up_actions>"
	msg := func(id, phase, delivery string) jsontext.Value {
		data, err := json.Marshal(map[string]string{"id": id, "type": "agentMessage", "phase": phase, "delivery": delivery, "text": text})
		if err != nil {
			t.Fatal(err)
		}
		return data
	}
	for _, tc := range []struct {
		name, status string
		item         jsontext.Value
		want         int
	}{
		{"completed", "completed", msg("last", "", ""), 1},
		{"interrupted", "interrupted", msg("last", "final_answer", ""), 0},
		{"running", "inProgress", msg("last", "final_answer", ""), 0},
		{"failed", "failed", msg("last", "final_answer", ""), 0},
		{"commentary", "completed", msg("last", "commentary", ""), 0},
		{"async", "completed", msg("last", "final_answer", "async"), 0},
		{"partial", "completed", msg("last", "partial_answer", ""), 0},
		{"later user input", "completed", jsontext.Value(`{"id":"steer","type":"userMessage","content":[{"type":"text","text":"Stop"}]}`), 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := &directNativeConnection{mainThread: "root", threadMeta: make(map[string]directThreadMeta), items: make(map[string][]*directItemRecord), itemsByID: make(map[directItemKey]*directItemRecord)}
			c.hydrateThreadTurnsLocked("root", []directWireTurn{
				{ID: "old", Status: "completed", Items: []jsontext.Value{msg("first", "final_answer", "")}},
				{ID: "current", Status: tc.status, Items: []jsontext.Value{msg("earlier", "", ""), tc.item}},
			})
			choices := c.availableFollowUpsLocked("root")
			if len(choices) != tc.want || (tc.want > 0 && choices[0].Turn != "current") {
				t.Fatalf("restored choices: %+v", choices)
			}
		})
	}
}
