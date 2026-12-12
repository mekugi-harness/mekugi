package launch

import (
	"encoding/json/jsontext"
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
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
		`{"type":"agentMail","id":"reply","kind":"reply","completionActivityId":"completion","sender":"/root/worker","recipient":"/root","text":"## Summary\nReopen passed.\n\n## Details\nThe exact transcript was checked.","summary":"Reopen passed.","details":"The exact transcript was checked.","sourceReceipts":[{"reference":"mchanges:amber1","diagnostic":null}]}`,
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
	const reset = `{"type":"contextCompaction","id":"reset","summaryFree":true,"contextTokens":171300,"contextWindow":285000,"startedAtMs":1700000093000,"completedAtMs":1700000094120,"sourceAcquisition":{"purpose":"reload","sources":[{"reference":"@README.md","kind":"file","success":true},{"reference":"@go.mod","kind":"file","success":true},{"reference":"@missing.md","kind":"file","success":false,"diagnostic":"File not found."}]}}`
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

	const width, height = 92, 83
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
			ev.Frame.Main.Entries[0].Restored &&
			ev.Frame.Family != nil && len(ev.Frame.View.Caption.Limits) == 2
	})
	reopened.assert("agent-transcript-reopened", restored, width, height)
	assertLegacyAgentWaitDetails(reopened, restored, "agent-legacy-wait-reopened-details")
	assertNativeResetDetails(reopened, restored, "agent-reset-reopened-details")
}

func assertMatchingEntryDetails(f *nativeParitySnapshot, frame sessionapi.NativeEvent, name, missing string, match func(activity.Entry) bool) {
	f.t.Helper()
	entries := frame.Frame.Main.Entries
	index := slices.IndexFunc(entries, match)
	if index < 0 {
		f.t.Fatal(missing)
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

func assertLegacyAgentWaitDetails(f *nativeParitySnapshot, frame sessionapi.NativeEvent, name string) {
	assertMatchingEntryDetails(f, frame, name, "legacy wait reply missing from terminal publication", func(entry activity.Entry) bool {
		return strings.HasPrefix(entry.Text, "Finished waiting") && len(entry.Values) > 0 &&
			strings.Contains(entry.Values[0].Body, "Found two failing fixtures.")
	})
}

func assertNativeResetDetails(f *nativeParitySnapshot, frame sessionapi.NativeEvent, name string) {
	assertMatchingEntryDetails(f, frame, name, "successful reset missing from terminal publication", func(entry activity.Entry) bool {
		return entry.ContextBoundary && strings.HasPrefix(entry.Values[0].Label, "Context reset")
	})
}

func TestNativeResetUsage(t *testing.T) {
	f := newNativeParitySnapshot(t)
	cases := []struct{ fields, label string }{
		{`"summaryFree":true`, "Context reset"},
		{`"summaryFree":true,"contextTokens":null,"contextWindow":285000`, "Context reset"},
		{`"summaryFree":true,"contextTokens":0,"contextWindow":null`, "Context reset at 0 tokens"},
		{`"summaryFree":true,"contextTokens":42,"contextWindow":0`, "Context reset at 42 tokens"},
		{`"summaryFree":true,"contextTokens":125,"contextWindow":1000`, "Context reset at 13% (125 tokens)"},
	}
	for i, tc := range cases {
		f.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn","item":{"type":"contextCompaction","id":"reset-%d",%s}}`, i, tc.fields))
	}
	frame := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == len(cases)
	})
	for i, entry := range frame.Frame.Main.Entries {
		if got, want := entry.Values[0].Label, cases[i].label; got != want {
			t.Errorf("%s: got %q, want %q", cases[i].fields, got, want)
		}
	}
}

func TestNativeSubAgentCompletionPendingAndDelayedDelivery(t *testing.T) {
	f := newNativeParitySnapshot(t)
	item := func(turn, payload string) {
		f.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":%q,"item":%s}`, turn, payload))
	}
	start := func(id string) {
		f.notify("turn/started", fmt.Sprintf(`{"threadId":"thr-main","turn":{"id":%q,"startedAt":1700000090}}`, id))
	}

	const (
		adjacentStart = `{"type":"subAgentActivity","id":"spawn-adj","kind":"started","agentThreadId":"schema","agentPath":"/root/schema_check","assignment":"Inspect schema."}`
		adjacentDone  = `{"type":"subAgentActivity","id":"subagent-completed-adj","kind":"completed","agentThreadId":"schema","agentPath":"/root/schema_check"}`
		followupTask  = `{"type":"collabAgentToolCall","id":"follow-sep","tool":"followupTask","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["schema"],"observation":{"agentNames":["/root/schema_check"]},"prompt":"Verify delayed follow-up."}`
		parentWork    = `{"type":"commandExecution","id":"cmd-mid","command":"printf retry","status":"completed","exitCode":0,"source":"agent"}`
		separatedDone = `{"type":"subAgentActivity","id":"subagent-completed-sep","kind":"completed","agentThreadId":"schema","agentPath":"/root/schema_check"}`
	)

	start("turn-1")
	for _, step := range []string{adjacentStart, adjacentDone, followupTask, parentWork, separatedDone} {
		item("turn-1", step)
	}
	pendingLive := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 5
	})
	pendingScreen := ansi.Strip(strings.Join(f.rows(pendingLive, 92, 40), "\n"))
	if got := strings.Count(pendingScreen, "finished · reply pending"); got != 2 {
		t.Fatalf("expected 2 reply-pending rows before mail delivery, got %d:\n%s", got, pendingScreen)
	}
	if strings.Contains(pendingScreen, "re: assignment") {
		t.Fatalf("bodyless completion attached assignment quote:\n%s", pendingScreen)
	}

	pendingHistory := fmt.Sprintf(`[{"id":"turn-1","status":"completed","items":[%s]}]`,
		strings.Join([]string{adjacentStart, adjacentDone, followupTask, parentWork, separatedDone}, ","))
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(_ jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws","name":"Direct Session","turns":` + pendingHistory + `}}`)
	}
	f.server.overrides["thread/read"] = f.server.overrides["thread/resume"]
	f.server.mu.Unlock()
	if err := f.conn.Close(); err != nil {
		t.Fatal(err)
	}
	reopenedPending := openNativeParitySnapshot(t, f.server, f.socket, "thr-main")
	resumedPendingEv := reopenedPending.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 5
	})
	resumedPendingScreen := ansi.Strip(strings.Join(reopenedPending.rows(resumedPendingEv, 92, 40), "\n"))
	if got := strings.Count(resumedPendingScreen, "finished · reply pending"); got != 2 {
		t.Fatalf("expected 2 reply-pending rows on resume before mail delivery, got %d:\n%s", got, resumedPendingScreen)
	}
	if strings.Contains(resumedPendingScreen, "re: assignment") {
		t.Fatalf("resumed bodyless completion attached assignment quote:\n%s", resumedPendingScreen)
	}

	const (
		adjacentReply = `{"type":"agentMail","id":"amsg-adj","kind":"reply","completionActivityId":"subagent-completed-adj","sender":"/root/schema_check","recipient":"/root","text":"Schema matches."}`
		emptyReply    = `{"type":"agentMail","id":"amsg-sep","kind":"reply","completionActivityId":"subagent-completed-sep","sender":"/root/schema_check","recipient":"/root","text":"   \n","sourceReceipts":[{"reference":"mchanges:amber1","diagnostic":null}]}`
	)
	reopenedPending.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-2","startedAt":1700000120}}`)
	reopenedPending.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn-2","item":%s}`, adjacentReply))
	reopenedPending.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn-2","item":%s}`, emptyReply))
	reopenedPending.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-2","status":"completed","durationMs":1000}}`)

	deliveredEv := reopenedPending.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 7 && ev.Frame.View.Status.Composer.CompletionKnown
	})
	deliveredScreen := ansi.Strip(strings.Join(reopenedPending.rows(deliveredEv, 92, 40), "\n"))
	if strings.Contains(deliveredScreen, "reply pending") {
		t.Fatalf("delivered replies did not suppress provisional pending markers:\n%s", deliveredScreen)
	}
	if !strings.Contains(deliveredScreen, "Schema matches.") {
		t.Fatalf("delivered reply body missing:\n%s", deliveredScreen)
	}
	if !strings.Contains(deliveredScreen, "finished · no response") {
		t.Fatalf("empty reply did not render explicit no-response label:\n%s", deliveredScreen)
	}
	if !strings.Contains(deliveredScreen, "Attached mchanges:amber1") {
		t.Fatalf("empty reply dropped source receipts:\n%s", deliveredScreen)
	}
}
