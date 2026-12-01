package launch

import (
	"encoding/json/jsontext"
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestUISnapshotNativeAgentTranscript(t *testing.T) {
	f := newNativeParitySnapshot(t)
	item := func(method, turn, item string) {
		f.notify("item/"+method, fmt.Sprintf(`{"threadId":"thr-main","turnId":%q,"item":%s}`, turn, item))
	}
	start := func(id string) {
		f.notify("turn/started", fmt.Sprintf(`{"threadId":"thr-main","turn":{"id":%q,"startedAt":1700000090}}`, id))
	}
	finish := func(id, status string) {
		f.notify("turn/completed", fmt.Sprintf(`{"threadId":"thr-main","turn":{"id":%q,"status":%q,"durationMs":18000}}`, id, status))
	}
	start("interaction")
	beforeWait := []string{
		`{"type":"commandExecution","id":"cmd","command":"printf scan","status":"completed","exitCode":0,"source":"userShell"}`,
		`{"type":"subAgentActivity","id":"spawn-first","kind":"started","agentThreadId":"worker","agentPath":"/root/worker","assignment":"Review the terminal transcript.","model":"gpt-6","reasoningEffort":"high"}`,
		`{"type":"subAgentActivity","id":"spawn-second","kind":"started","agentThreadId":"contract","agentPath":"/root/contract","assignment":"Review the native contract."}`,
		`{"type":"collabAgentToolCall","id":"spawn-failed","tool":"spawnAgent","status":"failed","senderThreadId":"thr-main","receiverThreadIds":[]}`,
		`{"type":"collabAgentToolCall","id":"follow","tool":"followupTask","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["worker"],"observation":{"agentNames":["/root/worker"]},"prompt":"Check reopened sessions too."}`,
		`{"type":"collabAgentToolCall","id":"message","tool":"sendMessage","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"],"observation":{"agentNames":["/root/contract"]},"prompt":"Use the native activity item."}`,
		`{"type":"agentMail","id":"incoming-assignment","kind":"assignment","sender":"/root/contract","recipient":"/root","text":"Review the final fixture."}`,
		`{"type":"agentMail","id":"incoming-message","kind":"message","sender":"/root/worker","recipient":"/root","text":"The launch path is covered."}`,
		`{"type":"agentSideQuestion","id":"side","target":"/root/worker","question":"Did replay keep the assignment?","answer":"## Summary\nYes, it kept the assignment.\n\n## Details\nThe stored item keeps its own route."}`,
	}
	for _, step := range beforeWait {
		item("completed", "interaction", step)
	}
	const waiting = `{"type":"collabAgentToolCall","id":"wait","tool":"wait","status":"inProgress","senderThreadId":"thr-main","receiverThreadIds":["worker","contract"],"observation":{"agentNames":["/root/worker","/root/contract"],"wait":{"mode":"all"}},"startedAtMs":1700000094000}`
	const parallel = `{"type":"collabAgentToolCall","id":"parallel-wait","tool":"wait","status":"inProgress","senderThreadId":"thr-main","receiverThreadIds":["contract"],"observation":{"agentNames":["/root/contract"],"wait":{"mode":"any"}},"startedAtMs":1700000096000}`
	item("started", "interaction", waiting)
	item("started", "interaction", parallel)
	active := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == len(beforeWait)+2
	})
	if got := active.Frame.View.Status.Composer; got.Text != "Waiting for agents" ||
		!got.Wait.Since.Equal(time.Unix(1700000094, 0)) || got.Wait.Elapsed != 0 {
		t.Fatalf("overlapping waits did not pause the active clock at the first start: %+v", got)
	}
	f.assert("agent-transcript-wait", active, 92, 43)

	const finishedWait = `{"type":"collabAgentToolCall","id":"wait","tool":"wait","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["worker","contract"],"agentsStates":{"worker":{"status":"completed"},"contract":{"status":"running"}},"observation":{"agentNames":["/root/worker","/root/contract"],"wait":{"mode":"all","wakeReason":"message","readyThreadIds":["worker"]}},"startedAtMs":1700000094000,"completedAtMs":1700000100000}`
	const finishedParallel = `{"type":"collabAgentToolCall","id":"parallel-wait","tool":"wait","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"],"agentsStates":{"contract":{"status":"running"}},"observation":{"agentNames":["/root/contract"],"wait":{"mode":"any","wakeReason":"progress","readyThreadIds":[]}},"startedAtMs":1700000096000,"completedAtMs":1700000104000}`
	item("completed", "interaction", finishedWait)
	item("completed", "interaction", finishedParallel)
	settled := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Status.Composer.Wait.Elapsed == 10*time.Second
	})
	if got := settled.Frame.View.Status.Composer; got.Text != "Working" || !got.Wait.Since.IsZero() {
		t.Fatalf("settled waits did not resume the work clock: %+v", got)
	}
	const workerCompletion = `{"type":"subAgentActivity","id":"completion","kind":"completed","agentThreadId":"worker","agentPath":"/root/worker"}`
	afterWait := []string{
		workerCompletion,
		`{"type":"subAgentActivity","id":"independent-completion","kind":"completed","agentThreadId":"nested","agentPath":"/root/worker/nested"}`,
		`{"type":"subAgentActivity","id":"completion-without-mail","kind":"completed","agentThreadId":"other","agentPath":"/root/other"}`,
		`{"type":"agentMail","id":"reply","kind":"reply","completionActivityId":"completion","sender":"/root/worker","recipient":"/root","text":"## Summary\nReopen passed.\n\n## Details\nThe exact transcript was checked.","summary":"Reopen passed.","details":"The exact transcript was checked."}`,
		`{"type":"agentMail","id":"failure","kind":"failed","sender":"/root/contract","recipient":"/root","text":"The agent could not finish the contract review."}`,
		`{"type":"subAgentActivity","id":"interrupt","kind":"interrupted","agentThreadId":"worker","agentPath":"/root/worker"}`,
		`{"type":"collabAgentToolCall","id":"interrupt-failed","tool":"interruptAgent","status":"failed","senderThreadId":"thr-main","receiverThreadIds":["gone"],"observation":{"agentNames":["/root/gone"]}}`,
		`{"type":"collabAgentToolCall","id":"list","tool":"listAgents","status":"completed","senderThreadId":"thr-main","receiverThreadIds":[],"observation":{"agentNames":["/root/worker","/root/contract"]}}`,
		`{"type":"collabAgentToolCall","id":"inspect","tool":"inspectAgent","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["worker"],"observation":{"agentNames":["/root/worker"]}}`,
		`{"type":"subAgentActivity","id":"older-interaction","kind":"interacted","agentThreadId":"worker","agentPath":"/root/worker"}`,
		`{"type":"collabAgentToolCall","id":"legacy-input","tool":"sendInput","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"],"prompt":"Retained input."}`,
		`{"type":"collabAgentToolCall","id":"legacy-wait","tool":"wait","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"],"agentsStates":{"contract":{"status":"completed","message":"Found two failing fixtures."}}}`,
		`{"type":"collabAgentToolCall","id":"legacy-resume","tool":"resumeAgent","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"]}`,
		`{"type":"collabAgentToolCall","id":"legacy-close","tool":"closeAgent","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["contract"]}`,
	}
	for _, step := range afterWait {
		item("completed", "interaction", step)
	}
	finish("interaction", "completed")
	completed := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Composer.CompletionKnown })
	if elapsed := completed.Frame.View.Status.Composer.Completion; elapsed != 8*time.Second {
		t.Fatalf("expected 8 seconds of active work, got %s", elapsed)
	}

	const compaction = `{"type":"contextCompaction","id":"compact","summary":"The native summary is retained.","startedAtMs":1700000091000,"completedAtMs":1700000092500}`
	const reset = `{"type":"contextCompaction","id":"reset","summaryFree":true,"startedAtMs":1700000093000,"completedAtMs":1700000094120,"sourceAcquisition":{"purpose":"reload","sources":[{"reference":"@README.md","kind":"file","success":true},{"reference":"@missing.md","kind":"file","success":false,"diagnostic":"File not found."}]}}`
	const failedReset = `{"type":"contextResetOutcome","id":"context-reset:failed-reset","status":"failed","diagnostic":"Reload selection could not be acquired."}`
	const canceledReset = `{"type":"contextResetOutcome","id":"context-reset:canceled-reset","status":"canceled"}`
	start("context")
	item("completed", "context", compaction)
	item("completed", "context", reset)
	finish("context", "completed")
	start("failed-reset")
	item("started", "failed-reset", `{"type":"contextCompaction","id":"pending-reset","summaryFree":true}`)
	item("completed", "failed-reset", failedReset)
	finish("failed-reset", "failed")
	start("canceled-reset")
	item("completed", "canceled-reset", canceledReset)
	finish("canceled-reset", "interrupted")

	const width, height = 92, 80
	live := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Status.Composer.Text == "Interrupted" && !ev.Frame.Facts.Busy
	})
	f.assert("agent-transcript-live", live, width, height)
	assertLegacyAgentWaitDetails(f, live, "agent-legacy-wait-live-details")
	assertNativeResetDetails(f, live, "agent-reset-live-details")

	// A saved reply can precede its explicitly identified completion marker.
	interactions := slices.Concat(beforeWait, []string{finishedWait, finishedParallel}, afterWait[1:], []string{workerCompletion})
	history := fmt.Sprintf(`[
		{"id":"interaction","status":"completed","items":[%s]},
		{"id":"context","status":"completed","items":[%s,%s]},
		{"id":"failed-reset","status":"failed","items":[%s]},
		{"id":"canceled-reset","status":"interrupted","items":[%s]}
	]`, strings.Join(interactions, ","), compaction, reset, failedReset, canceledReset)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(_ jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws","name":"Direct Session","turns":` + history + `}}`)
	}
	f.server.overrides["thread/read"] = f.server.overrides["thread/resume"]
	f.server.mu.Unlock()
	if err := f.conn.Close(); err != nil {
		t.Fatal(err)
	}
	reopened := openNativeParitySnapshot(t, f.server, f.socket, "thr-main")
	restored := reopened.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == len(interactions)+4 &&
			ev.Frame.Main.Entries[0].Restored
	})
	reopened.assert("agent-transcript-reopened", restored, width, height)
	assertLegacyAgentWaitDetails(reopened, restored, "agent-legacy-wait-reopened-details")
	assertNativeResetDetails(reopened, restored, "agent-reset-reopened-details")
}

func assertLegacyAgentWaitDetails(f *nativeParitySnapshot, frame sessionapi.NativeEvent, name string) {
	f.t.Helper()
	entries := frame.Frame.Main.Entries
	index := slices.IndexFunc(entries, func(entry activity.Entry) bool {
		return strings.HasPrefix(entry.Text, "Finished waiting") && len(entry.Values) > 0 &&
			strings.Contains(entry.Values[0].Body, "Found two failing fixtures.")
	})
	if index < 0 {
		f.t.Fatal("legacy wait reply missing from terminal publication")
	}
	f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeEntryDetails, Source: entries[index].Seq,
	}})
	details := f.await(func(ev sessionapi.NativeEvent) bool {
		view := ev.Frame.Details
		return view != nil && len(view.View.Pages) > 0 && view.View.Pages[0].Source == entries[index].Seq
	})
	f.assert(name, details, 92, 20)
}

func assertNativeResetDetails(f *nativeParitySnapshot, frame sessionapi.NativeEvent, name string) {
	f.t.Helper()
	entries := frame.Frame.Main.Entries
	reset := slices.IndexFunc(entries, func(entry activity.Entry) bool {
		return entry.ContextBoundary && strings.HasPrefix(entry.Values[0].Label, "Context reset")
	})
	if reset < 0 {
		f.t.Fatal("successful reset missing from terminal publication")
	}
	f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeEntryDetails, Source: entries[reset].Seq,
	}})
	details := f.await(func(ev sessionapi.NativeEvent) bool {
		view := ev.Frame.Details
		return view != nil && len(view.View.Pages) > 0 && view.View.Pages[0].Source == entries[reset].Seq
	})
	f.assert(name, details, 92, 20)
}
