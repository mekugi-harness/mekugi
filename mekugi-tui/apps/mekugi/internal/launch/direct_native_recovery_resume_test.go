package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
)

func TestNativeReconnectDrainsNotificationsWhileResuming(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		send := func(method string, params string) {
			f.server.send(t, map[string]any{"jsonrpc": "2.0", "method": method, "params": jsontext.Value(params)})
		}
		send("item/started", `{"threadId":"thr-main","turnId":"live","item":{"type":"agentMessage","id":"msg","text":""}}`)
		for range 600 {
			send("item/agentMessage/delta", `{"threadId":"thr-main","turnId":"live","itemId":"msg","delta":"x"}`)
		}
		send("item/agentMessage/delta", `{"threadId":"thr-main","turnId":"live","itemId":"msg","delta":"!"}`)
		return jsontext.Value(`{"thread":{"id":"thr-main","turns":[]}}`)
	}
	old := f.server.conn
	f.server.mu.Unlock()
	_ = old.CloseNow()
	next, err := f.conn.Reconnect(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
	want := strings.Repeat("x", 600) + "!"
	awaitDirectEvent(t, next.(*directNativeConnection), func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 && ev.Frame.Main.Entries[0].Text == want
	})
}

func TestNativeReconnectOneOffQuotaAfterMainSwitch(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.send(sessionapi.NativeOperation{Command: new("/oneoff inspect")})
	f.notify("turn/started", `{"threadId":"thr-side","turn":{"id":"side-turn","status":"inProgress"}}`)
	opened := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Interrupt.Turn == "side-turn"
	}).Frame.View
	if len(opened.Caption.Limits) != 2 {
		t.Fatalf("new One-off lost Main's limits: %+v", opened.Caption.Limits)
	}

	// Keep the Codex One-off while switching Main to a custom provider.
	const custom = "6caf6016-5bc6-4f9d-a1bb-cd473ca588ef"
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(raw jsontext.Value) any {
		var args struct {
			ID string `json:"threadId"`
		}
		if err := json.Unmarshal(raw, &args); err != nil {
			return mockRPCError(err.Error())
		}
		switch args.ID {
		case custom:
			return jsontext.Value(`{"thread":{"id":"` + custom + `","cwd":"/tmp/ws"},"modelProvider":"custom","model":"vendor-model"}`)
		case "thr-side":
			return jsontext.Value(`{"thread":{"id":"thr-side","threadSource":"mekugi_side","cwd":"/tmp/restored-side","turns":[{"id":"side-turn","status":"inProgress"}]},"modelProvider":"openai","model":"gpt-5"}`)
		default:
			return mockRPCError("unexpected resume")
		}
	}
	f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"` + custom + `","agentRole":"root","status":{"type":"idle"}}]}`)
	}
	f.server.overrides["account/rateLimits/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"rateLimits":{}}`)
	}
	old := f.server.conn
	f.server.mu.Unlock()
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{Thread: opened.Main}})
	f.send(sessionapi.NativeOperation{Command: new("/resume " + custom)})
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{Thread: opened.SideThread}})
	_ = old.CloseNow()
	next, err := f.conn.Reconnect(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
	f.conn = next.(*directNativeConnection)
	f.client.connection = next
	restored := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Interrupt.Turn == "side-turn"
	}).Frame.View
	if restored.SourceWorkspace() != "/tmp/restored-side" {
		t.Fatalf("restored One-off directory = %q", restored.SourceWorkspace())
	}
	if restored.Main.ID != custom || restored.Input != opened.SideThread || len(restored.Caption.Limits) != 0 {
		t.Fatalf("restored Main=%+v input=%+v limits=%+v", restored.Main, restored.Input, restored.Caption.Limits)
	}

	f.notify("account/rateLimits/updated", `{"threadId":"thr-side","rateLimits":{"limitId":"codex","secondary":{"usedPercent":63,"windowDurationMins":10080}}}`)
	f.notify("account/rateLimits/updated", `{"threadId":"thr-side","rateLimits":{"primary":{"usedPercent":15,"windowDurationMins":300}}}`)
	f.notify("account/rateLimits/updated", `{"threadId":"thr-main","rateLimits":{"secondary":{"usedPercent":93,"windowDurationMins":10080}}}`)
	// Wait for the next usage event so a dropped limit fails at the caption.
	f.notify("thread/tokenUsage/updated", `{"threadId":"thr-side","tokenUsage":{"modelContextWindow":64000}}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Caption.ContextWindow == 64000 })
	screen := renderDirectNativeText(t, f, ev, time.Unix(1700000100, 0), 120, 14)
	if !strings.Contains(screen, "5h 85% left") || !strings.Contains(screen, "Weekly 37% left") {
		t.Fatalf("missing live One-off quota:\n%s", screen)
	}
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{Thread: restored.Main}})
	main := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Input.ID == custom })
	if limits := main.Frame.View.Caption.Limits; len(limits) != 0 {
		t.Fatalf("One-off quota leaked into custom Main: %+v", limits)
	}
}

func TestNativeReconnectLoadsOwnersForSelectedSubagent(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-worker","parentThreadId":"middle","canAcceptDirectInput":false,"turns":[{"id":"saved-turn","items":[{"id":"saved","type":"agentMessage","text":"before restart"}]}]}}`)
	}
	f.server.mu.Unlock()
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{
		Thread: sessionpresentation.Thread{ID: "thr-worker", Caller: "/root/worker"},
	}})
	f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-worker" && ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) > 0
	})
	f.server.mu.Lock()
	old := f.server.conn
	f.server.mu.Unlock()
	_ = old.CloseNow()

	replacement := startMockNativeAppServer(t, f.socket)
	parents := map[string]string{"thr-worker": "middle", "middle": "thr-main"}
	loaded := map[string]bool{}
	var resumed, released []string
	type params struct {
		ID           string `json:"threadId"`
		ExcludeTurns bool   `json:"excludeTurns"`
		IncludeTurns bool   `json:"includeTurns"`
	}
	replacement.overrides["thread/read"] = func(p jsontext.Value) any {
		var args params
		if err := json.Unmarshal(p, &args); err != nil || args.IncludeTurns {
			return mockRPCError("expected parent metadata read")
		}
		return map[string]any{"thread": map[string]any{"id": args.ID, "parentThreadId": parents[args.ID], "status": map[string]string{"type": "notLoaded"}}}
	}
	replacement.overrides["thread/resume"] = func(p jsontext.Value) any {
		var args params
		if err := json.Unmarshal(p, &args); err != nil {
			return mockRPCError(err.Error())
		}
		if parent := parents[args.ID]; parent != "" && !loaded[parent] {
			return mockRPCError("owner not loaded")
		}
		if args.ExcludeTurns != (args.ID == "middle") {
			return mockRPCError("incorrect history selection")
		}
		replacement.mu.Lock()
		loaded[args.ID] = true
		resumed = append(resumed, args.ID)
		replacement.mu.Unlock()
		return map[string]any{"thread": map[string]any{"id": args.ID, "parentThreadId": parents[args.ID], "canAcceptDirectInput": args.ID == "thr-main"}}
	}
	replacement.overrides["thread/unsubscribe"] = func(p jsontext.Value) any {
		var args params
		if err := json.Unmarshal(p, &args); err != nil {
			return mockRPCError(err.Error())
		}
		replacement.mu.Lock()
		released = append(released, args.ID)
		replacement.mu.Unlock()
		return map[string]string{"status": "unsubscribed"}
	}
	next, err := f.conn.Reconnect(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
	ev, err := next.Next()
	if err != nil || ev.Frame.View.Main.ID != "thr-main" || ev.Frame.View.Displayed.ID != "thr-worker" {
		t.Fatalf("recovered view: main=%q, err=%v", ev.Frame.View.Main.ID, err)
	}
	replacement.send(t, map[string]any{"jsonrpc": "2.0", "method": "item/completed", "params": jsontext.Value(`{"threadId":"thr-worker","turnId":"live","item":{"id":"new","type":"agentMessage","text":"after restart"}}`)})
	awaitDirectEvent(t, next.(*directNativeConnection), func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) == 1 && ev.Frame.Agents.Entries[0].Text == "after restart"
	})
	replacement.mu.Lock()
	defer replacement.mu.Unlock()
	if !slices.Equal(resumed, []string{"thr-main", "middle", "thr-worker"}) || !slices.Equal(released, []string{"middle"}) {
		t.Fatalf("resume=%v release=%v", resumed, released)
	}
}

func TestNativeReconnectRestoresConfirmedSettingsInsteadOfLaunchOverrides(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	peer := startMockNativeAppServer(t, socket)
	peer.overrides["thread/start"] = func(jsontext.Value) any {
		return map[string]any{"thread": map[string]string{"id": "saved"}, "model": "initial", "reasoningEffort": "low"}
	}
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, []string{"--low", "--yolo", "-m", "initial"}, "", "work")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	first := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID == "saved" })
	if _, err := conn.Send(ctx, first.Target(), sessionapi.NativeOperation{Command: new("/effort high")}); err != nil {
		t.Fatal(err)
	}
	peer.send(t, map[string]any{"jsonrpc": "2.0", "method": "thread/settings/updated", "params": map[string]any{"threadId": "saved", "threadSettings": map[string]string{"effort": "high"}}})
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Caption.Effort == "high" })

	peer.mu.Lock()
	updates := peer.params["thread/settings/update"]
	var update struct {
		ID     string `json:"threadId"`
		Effort string `json:"effort"`
	}
	if len(updates) != 1 || json.Unmarshal(updates[0], &update) != nil || update.ID != "saved" || update.Effort != "high" {
		peer.mu.Unlock()
		t.Fatalf("unexpected update: %v", updates)
	}
	peer.overrides["thread/resume"] = func(p jsontext.Value) any {
		var args struct {
			ID     string `json:"threadId"`
			Family struct {
				Profile     string            `json:"profile"`
				Environment map[string]string `json:"environment"`
			} `json:"family"`
		}
		if err := json.Unmarshal(p, &args, json.RejectUnknownMembers(true)); err != nil || args.ID != update.ID || args.Family.Profile != "work" {
			return mockRPCError("unexpected reconnect overrides or missing family")
		}
		return map[string]any{"thread": map[string]string{"id": update.ID}, "reasoningEffort": update.Effort}
	}
	old := peer.conn
	peer.mu.Unlock()
	_ = old.CloseNow()
	next, err := conn.Reconnect(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
	ev, err := next.Next()
	if err != nil || ev.Frame.View.Caption.Effort != "high" {
		t.Fatalf("recovered effort=%q err=%v", ev.Frame.View.Caption.Effort, err)
	}
}
