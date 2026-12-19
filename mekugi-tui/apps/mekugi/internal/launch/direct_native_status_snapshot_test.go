package launch

import (
	"encoding/json/jsontext"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotNativeComposerTurnStatus(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-1","startedAt":1700000080}}`)
	f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Interrupt.Turn == "turn-1" && ev.Frame.View.Status.Session.Running
	})
	f.send(sessionapi.NativeOperation{Composer: &sessionapi.NativeComposerInput{
		Intent: sessionpresentation.ComposerIntent{Thread: "thr-main", Operation: sessionpresentation.SubmitComposer},
		Draft:  composer.Draft{Text: "Check retained inputs."},
	}})
	steering := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.View.Pending.Waiting) == 1 })
	f.assert("steering-status", steering, 88, 13)

	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-1","status":"interrupted","durationMs":600}}`)
	interrupted := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Status.Session.Text == "Interrupted"
	})
	f.assert("interrupted-status", interrupted, 88, 13)

	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-2","startedAt":1700000080}}`)
	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-1","status":"interrupted"}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-2",
		"item":{"type":"userMessage","id":"second","content":[{"type":"text","text":"Finish the check."}]}}`)
	working := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	if !working.Frame.View.Status.Session.Running || working.Frame.View.Interrupt.Turn != "turn-2" {
		t.Fatal("old completion displaced the active turn")
	}
	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-2","status":"completed","durationMs":10000}}`)
	completed := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Session.Text == "Completed" })
	f.assert("completed-status", completed, 88, 13)
}

func TestUISnapshotNativeReadOnlyComposer(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.client.editor("main").InsertText("!kept draft")
	const width, height = 88, 11

	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"main-turn","startedAt":1700000080}}`)
	admitted := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Session.Running })
	admitted.Frame.View.Admission.ReadOnly = true
	uisnapshot.AssertTerminal(t, "testdata/snapshots/native-read-only-admission.txt", f.rows(admitted, width, height), width)

	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"main-turn","status":"completed"}}`)
	f.await(func(ev sessionapi.NativeEvent) bool { return !ev.Frame.Facts.Busy })
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-worker","extra":{"activity":"Checking the parser"},
			"turns":[{"id":"child-turn","status":"inProgress","startedAt":1700000090}]}}`)
	}
	f.server.mu.Unlock()
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{
		Thread: sessionpresentation.Thread{ID: "thr-worker", Caller: "/root/worker"},
	}})
	child := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-worker" && ev.Frame.View.Status.Session.Text == "Checking the parser"
	})
	uisnapshot.AssertTerminal(t, "testdata/snapshots/native-read-only-child-active.txt", f.rows(child, width, height), width)
	if child.Frame.Facts.Busy || !child.Frame.View.Status.Animating || !f.client.advancePresentation(time.Unix(1700000102, 0)) {
		t.Fatal("child activity must animate without making Main busy")
	}

	f.notify("turn/completed", `{"threadId":"thr-worker","turn":{"id":"child-turn","status":"completed"}}`)
	f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Session.Text == "Completed" })
	f.notify("turn/started", `{"threadId":"thr-worker","turn":{"id":"child-next","startedAt":1700000092}}`)
	f.notify("thread/activity/updated", `{"rootThreadId":"thr-main","threadId":"thr-worker","activity":"Waiting for helper"}`)
	f.notify("item/started", `{"threadId":"thr-worker","turnId":"child-next","item":{"type":"collabAgentToolCall",
		"id":"wait","tool":"wait","status":"inProgress","senderThreadId":"thr-worker","receiverThreadIds":["helper"],
		"observation":{"agentNames":["/root/worker/helper"],"wait":{"mode":"all"}},"startedAtMs":1700000097000}}`)
	waiting := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Session.Text == "Waiting for agents" })
	f.assert("read-only-child-waiting", waiting, width, height)

	f.notify("thread/activity/updated", `{"rootThreadId":"thr-main","threadId":"thr-worker","activity":null}`)
	f.notify("item/completed", `{"threadId":"thr-worker","turnId":"child-next","item":{"type":"collabAgentToolCall",
		"id":"wait","tool":"wait","status":"interrupted","senderThreadId":"thr-worker","receiverThreadIds":["helper"],
		"observation":{"agentNames":["/root/worker/helper"],"wait":{"mode":"all"}},"startedAtMs":1700000097000,"completedAtMs":1700000100000}}`)
	settled := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Status.Session.Wait.Elapsed == 3*time.Second
	})
	f.assert("read-only-child-wait-settled", settled, width, height)
}

func TestUISnapshotNativeComposerCustomProviderQuota(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const id = "6caf6016-5bc6-4f9d-a1bb-cd473ca588ef"
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"` + id + `","cwd":"/tmp/ws"},
			"model":"custom/vendor-model","modelProvider":"custom"}`)
	}
	// The default subtree belongs to thr-main and includes an active worker.
	f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"` + id + `","agentRole":"root","status":{"type":"idle"}}]}`)
	}
	f.server.overrides["account/rateLimits/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"rateLimits":{"primary":null,"secondary":null}}`)
	}
	f.server.mu.Unlock()

	f.send(sessionapi.NativeOperation{Command: new("/resume " + id)})
	f.notify("account/rateLimits/updated", `{"threadId":"thr-main","rateLimits":{"secondary":{"usedPercent":21,"windowDurationMins":10080}}}`)
	f.notify("thread/tokenUsage/updated", `{"threadId":"`+id+`","tokenUsage":{
		"total":{"totalTokens":1200,"inputTokens":1000,"outputTokens":200},
		"last":{"totalTokens":1200},"modelContextWindow":64000}}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Main.ID == id && ev.Frame.View.Caption.ContextWindow == 64000 &&
			ev.Frame.Family != nil && ev.Frame.Family.Root == id
	})
	if len(ev.Frame.View.Caption.Limits) != 0 {
		t.Fatalf("custom provider displayed Codex quotas: %+v", ev.Frame.View.Caption.Limits)
	}
	f.assert("custom-provider-quota", ev, 96, 11)
}
