package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"io"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestNativeReconnectKeepsUnsubmittedFirstDraft(t *testing.T) {
	f := newNativeParitySnapshot(t)
	r := &nativeClientRuntime{ctx: f.ctx, active: &f.client, messages: make(chan nativeClientMessage), editors: make(map[[2]string]*composer.Editor)}
	r.start(&f.client, io.Discard)
	defer r.close()
	pump := func() {
		t.Helper()
		select {
		case msg := <-r.messages:
			if err := r.deliver(msg); err != nil {
				t.Fatal(err)
			}
		case <-f.ctx.Done():
			t.Fatal(f.ctx.Err())
		}
	}
	for r.active.event.Frame.View.Main.ID == "" {
		pump()
	}
	editor := r.active.editor("main")
	editor.Insert("unfinished first message")
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return mockRPCError("no rollout found for thread id thr-main")
	}
	f.server.overrides["thread/start"] = func(jsontext.Value) any {
		return map[string]any{"thread": map[string]any{"id": "fresh-main", "cwd": "/tmp/ws"}}
	}
	old := f.server.conn
	f.server.mu.Unlock()
	_ = old.CloseNow()
	for r.active.event.Frame.View.Main.ID != "fresh-main" {
		pump()
	}
	view := r.active.event.Frame.View
	if view.Displayed.ID != "fresh-main" || view.Input.ID != "fresh-main" ||
		r.active.editor("main") != editor || editor.Text != "unfinished first message" {
		t.Fatalf("lost first draft or draft target: input=%v displayed=%v draft=%q", view.Input, view.Displayed, r.active.editor("main").Text)
	}
	if r.editors[[2]string{view.Info.Workspace, "fresh-main"}] != editor || r.editors[[2]string{view.Info.Workspace, "thr-main"}] != nil {
		t.Fatal("editor still keyed to the lost thread")
	}
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	if len(f.server.params["thread/resume"]) != 1 || len(f.server.params["thread/start"]) != 2 || len(f.server.params["turn/start"]) != 0 {
		t.Fatalf("unexpected recovery requests: %v", f.server.methods)
	}
}

func TestNativeReconnectRecreatesUnsubmittedMainWithConfirmedSettings(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	conn, err := openDirectNativeConnection(t.Context(), socket, "/launch", nil,
		[]string{"--low", "--yolo", "-c", "bypass_hook_trust=false"}, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	command := func(text string) {
		t.Helper()
		if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{Command: &text}); err != nil {
			t.Fatal(err)
		}
	}
	command("/effort high")
	server.send(t, map[string]any{"method": "thread/settings/updated", "params": jsontext.Value(`{
		"threadId":"thr-main","threadSettings":{
			"model":"selected","modelProvider":"custom","effort":"high",
			"serviceTier":null,"cwd":"/selected","approvalPolicy":"on-request",
			"approvalsReviewer":"user","activePermissionProfile":{"id":":workspace"}
		}}`)})
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Caption.Effort == "high" })
	command("/effort low") // No confirmation before the daemon disappears.
	server.mu.Lock()
	old := server.conn
	server.mu.Unlock()
	_ = old.CloseNow()

	replacement := startMockNativeAppServer(t, socket)
	replacement.overrides["thread/resume"] = func(jsontext.Value) any {
		return mockRPCError("no rollout found for thread id thr-main")
	}
	replacement.overrides["thread/start"] = func(params jsontext.Value) any {
		want := map[string]any{
			"model": "selected", "modelProvider": "custom", "cwd": "/launch",
			"approvalPolicy": "on-request", "approvalsReviewer": "user",
			"sandbox": "danger-full-access",
			"config":  map[string]any{"model_reasoning_effort": "high", "bypass_hook_trust": false, "sandbox_mode": "danger-full-access"},
		}
		var got map[string]any
		if err := json.Unmarshal(params, &got); err != nil || !reflect.DeepEqual(got, want) {
			t.Errorf("replacement thread/start = %s, want %v", params, want)
		}
		return jsontext.Value(`{"thread":{"id":"replacement"},"reasoningEffort":"high"}`)
	}
	recovered, err := conn.Reconnect(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer recovered.Close()
	ev, err := recovered.Next()
	if err != nil || ev.Frame.View.Main.ID != "replacement" || ev.Frame.View.Caption.Effort != "high" {
		t.Fatalf("recreated Main = %s effort=%s err=%v", ev.Frame.View.Main.ID, ev.Frame.View.Caption.Effort, err)
	}
}

func TestNativeReconnectDoesNotReplaceSavedOrSubmittedMain(t *testing.T) {
	for _, tc := range []string{"resumed", "submitted", "different refusal"} {
		t.Run(tc, func(t *testing.T) {
			socket := filepath.Join(shortTempDir(t), "native.sock")
			server := startMockNativeAppServer(t, socket)
			resume := ""
			if tc == "resumed" {
				resume = "thr-main"
				server.overrides["thread/resume"] = func(jsontext.Value) any {
					return map[string]any{"thread": map[string]any{"id": "thr-main", "cwd": "/tmp/ws"}}
				}
			}
			f := openNativeParitySnapshot(t, server, socket, resume)
			if tc == "submitted" {
				server.mu.Lock()
				server.overrides["turn/start"] = func(jsontext.Value) any {
					server.mu.Lock()
					admitting := server.conn
					server.mu.Unlock()
					_ = admitting.CloseNow()
					return nil
				}
				server.mu.Unlock()
				op := sessionapi.NativeOperation{Composer: &sessionapi.NativeComposerInput{Draft: composer.Draft{Text: "possibly admitted"}}}
				if _, err := f.conn.Send(f.ctx, sessionapi.NativeTarget{}, op); err == nil {
					t.Fatal("expected lost first admission reply")
				}
			}
			reason := "no rollout found for thread id thr-main"
			if tc == "different refusal" {
				reason = "failed to load thread history"
			}
			server.mu.Lock()
			server.overrides["thread/resume"] = func(jsontext.Value) any { return mockRPCError(reason) }
			starts := len(server.params["thread/start"])
			server.mu.Unlock()
			if replacement, err := f.conn.Reconnect(f.ctx); err == nil {
				replacement.Close()
				t.Fatal("silently replaced the main thread")
			} else if refusal, ok := errors.AsType[*nativeAppServerRPCError](err); !ok || refusal.Message != reason {
				t.Fatalf("did not retain original refusal: %v", err)
			}
			server.mu.Lock()
			defer server.mu.Unlock()
			if len(server.params["thread/start"]) != starts {
				t.Fatalf("started a new main after resume failed: %v", server.methods)
			}
			if tc == "submitted" && len(server.params["turn/start"]) != 1 {
				t.Fatalf("replayed a possibly admitted first turn: %v", server.methods)
			}
		})
	}
}
