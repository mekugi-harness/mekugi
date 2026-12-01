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
