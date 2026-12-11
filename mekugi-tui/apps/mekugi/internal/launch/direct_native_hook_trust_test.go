package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

func (f *nativeParitySnapshot) approvalKeys(keys ...string) sessionapi.NativeOperation {
	f.t.Helper()
	f.client.calls = nil
	for _, key := range keys {
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key})
		f.client.refresh(time.Now())
	}
	for _, call := range f.client.calls {
		if call.operation.Approval != nil {
			return call.operation
		}
	}
	f.t.Fatalf("keys %q did not submit an approval", keys)
	return sessionapi.NativeOperation{}
}

func TestUISnapshotNativeStartupHookTrust(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	server.mu.Lock()
	server.overrides["thread/changes/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"workspace":"/tmp/ws","changes":[],"files":[]}`)
	}
	const resumed = "00000000-0000-0000-0000-000000000001"
	const bypassed = "00000000-0000-0000-0000-000000000002"
	server.overrides["thread/resume"] = func(params jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		if err := json.Unmarshal(params, &req); err != nil {
			return mockRPCError(err.Error())
		}
		return map[string]any{"thread": map[string]string{"id": req.ThreadID, "cwd": "/tmp/ws"}}
	}
	server.overrides["hooks/list"] = func(params jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		if err := json.Unmarshal(params, &req); err != nil {
			return mockRPCError(err.Error())
		}
		if req.ThreadID == bypassed {
			return jsontext.Value(`{"bypassHookTrust":true,"data":[{"cwd":"/tmp/ws","hooks":[
				{"key":"bypass","currentHash":"ignored","trustStatus":"untrusted"}
			]}]}`)
		}
		return jsontext.Value(`{"bypassHookTrust":false,"data":[{"cwd":"/tmp/ws","hooks":[
			{"key":"test.first","currentHash":"first","trustStatus":"untrusted","sourcePath":"/tmp/ws/hooks.json","eventName":"sessionStart","command":"printf hello","handlerType":"command","enabled":true},
			{"key":"test.modified","currentHash":"declaration/content","trustStatus":"modified","sourcePath":"/tmp/ws/hooks.json","eventName":"preToolUse","server":"review","tool":"lint","handlerType":"mcpTool","enabled":false},
			{"key":"existing","currentHash":"unchanged","trustStatus":"trusted","enabled":true}
		]}]}`)
	}
	attempt := 0
	server.overrides["hooks/trust"] = func(jsontext.Value) any {
		attempt++
		if attempt == 1 {
			return mockRPCError("store unavailable")
		}
		return map[string]any{}
	}
	server.mu.Unlock()

	f := openNativeParitySnapshot(t, server, socket, "")
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Approvals) == 2 })
	f.assert("startup-hook-trust", ev, 88, 20)

	f.send(f.approvalKeys("\r"))
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Approvals) == 1 })
	server.mu.Lock()
	saves := len(server.params["hooks/trust"])
	server.mu.Unlock()
	if saves != 0 {
		t.Fatalf("default choice wrote trust %d times", saves)
	}

	f.rows(ev, 88, 20)
	trust := f.approvalKeys("2", "\r")
	if _, err := f.conn.Send(f.ctx, sessionapi.NativeTarget{}, trust); err == nil || !strings.Contains(err.Error(), "store unavailable") {
		t.Fatalf("saving hook trust: %v", err)
	}
	f.send(trust) // A failed write must leave the exact review available to retry.
	f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Approvals) == 0 })
	f.send(sessionapi.NativeOperation{Command: new("/resume " + resumed)})
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID == resumed })
	if len(ev.Frame.Approvals) != 2 || ev.Frame.Approvals[0].Thread != resumed {
		t.Fatalf("replacement did not review its hooks: %v", ev.Frame.Approvals)
	}
	f.send(sessionapi.NativeOperation{Command: new("/resume " + bypassed)})
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID == bypassed })
	if len(ev.Frame.Approvals) != 0 {
		t.Fatalf("bypass opened hook trust prompts: %v", ev.Frame.Approvals)
	}
	server.mu.Lock()
	defer server.mu.Unlock()
	if len(server.params["hooks/list"]) != 3 {
		t.Fatalf("expected one hook inventory per session: %v", server.params["hooks/list"])
	}
	calls := server.params["hooks/trust"]
	if len(calls) != 2 {
		t.Fatalf("hook trust calls: %v", calls)
	}
	for _, raw := range calls {
		var got map[string]string
		if err := json.Unmarshal(raw, &got); err != nil ||
			len(got) != 3 || got["threadId"] != "thr-main" ||
			got["key"] != "test.modified" || got["currentHash"] != "declaration/content" {
			t.Fatalf("wrong hook trust request: %s (%v)", raw, err)
		}
	}
}

func TestNativePendingHookReviewBlocksInput(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	server.mu.Lock()
	server.overrides["hooks/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"hooks":[{"key":"new","currentHash":"h1","trustStatus":"untrusted","command":"echo hi"}]}]}`)
	}
	server.queueData = []map[string]any{{"id": "queued", "kind": "message", "input": appserver.Input("waiting")}}
	server.mu.Unlock()
	f := openNativeParitySnapshot(t, server, socket, "")
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"active"}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"active","item":`+questionBatch+`}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Approvals) == 1 && len(ev.Frame.Questions) == 1 && len(ev.Frame.View.Pending.Queued) == 1
	})
	blocked := func(name string, op sessionapi.NativeOperation) {
		t.Helper()
		if _, err := f.conn.Send(f.ctx, sessionapi.NativeTarget{}, op); !errors.Is(err, errHookReviewPending) {
			t.Errorf("%s during hook review: %v", name, err)
		}
	}
	for _, text := range []string{"hello", "!pwd", "/btw help", "/oneoff investigate", "/compact"} {
		blocked(text, sessionapi.NativeOperation{Composer: &sessionapi.NativeComposerInput{Draft: composer.Draft{Text: text}}})
	}
	blocked("steer", sessionapi.NativeOperation{Composer: &sessionapi.NativeComposerInput{
		Intent: sessionpresentation.ComposerIntent{Thread: "thr-main", Operation: sessionpresentation.SteerWaiting},
	}})
	blocked("answer", sessionapi.NativeOperation{Answers: &sessionapi.NativeAnswers{
		Call:    ev.Frame.Questions[0].ID,
		Answers: []sessionapi.NativeQuestionAnswer{{AnswerInput: prompt.AnswerInput{Question: "q8", Choice: 1}}},
	}})
	server.mu.Lock()
	defer server.mu.Unlock()
	for _, method := range []string{"thread/fork", "thread/shellCommand", "thread/compact/start", "turn/start", "turn/steer"} {
		if len(server.params[method]) != 0 {
			t.Errorf("%s sent before hook review", method)
		}
	}
}

func TestNativeForkPromptWaitsForHookTrust(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	const forked = "00000000-0000-0000-0000-000000000003"
	server.mu.Lock()
	server.overrides["thread/fork"] = func(jsontext.Value) any {
		return map[string]any{"thread": map[string]string{"id": forked, "cwd": "/tmp/ws"}}
	}
	server.overrides["hooks/list"] = func(params jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		if err := json.Unmarshal(params, &req); err != nil {
			return mockRPCError(err.Error())
		}
		if req.ThreadID != forked {
			return jsontext.Value(`{"bypassHookTrust":false,"data":[]}`)
		}
		return jsontext.Value(`{"bypassHookTrust":false,"data":[{"cwd":"/tmp/ws","hooks":[
			{"key":"fork.hook","currentHash":"h1","trustStatus":"untrusted","sourcePath":"/tmp/ws/hooks.json","eventName":"sessionStart","command":"echo hi","handlerType":"command","enabled":true}
		]}]}`)
	}
	server.mu.Unlock()

	f := openNativeParitySnapshot(t, server, socket, "")
	f.send(sessionapi.NativeOperation{Command: new("/fork investigate this")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Main.ID == forked && len(ev.Frame.Approvals) == 1
	})
	server.mu.Lock()
	turnsBefore := len(server.params["turn/start"])
	server.mu.Unlock()
	if turnsBefore != 0 {
		t.Fatalf("fork prompt started %d turns before hook review", turnsBefore)
	}

	f.rows(ev, 88, 20)
	f.send(f.approvalKeys("\r"))
	f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Approvals) == 0 })

	server.mu.Lock()
	turns := server.params["turn/start"]
	server.mu.Unlock()
	if len(turns) != 1 || !strings.Contains(string(turns[0]), `"threadId":"`+forked+`"`) || !strings.Contains(string(turns[0]), `"investigate this"`) {
		t.Fatalf("expected deferred fork prompt turn/start, got: %v", turns)
	}
}
