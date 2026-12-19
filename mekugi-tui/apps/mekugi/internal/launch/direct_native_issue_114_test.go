package launch

import (
	"context"
	"encoding/json/jsontext"
	"io"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestDirectNativeIssue114CommandDisplayCompactionAndOutcomes(t *testing.T) {
	f := newNativeParitySnapshot(t)
	// 1. Globbed rg search with structured stepDetails renders as Search, not Ran,
	//    and exit 1 with empty output is treated as NoMatch (not Failed).
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"search-1","type":"commandExecution",
		"command":"rg -n 'pattern' --glob '!*.lock' .gitignore CONTEXT* setup.sh",
		"cwd":"/tmp/ws","status":"failed","exitCode":1,"aggregatedOutput":"",
		"display":{
			"script":"rg -n 'pattern' --glob '!*.lock' .gitignore CONTEXT* setup.sh",
			"segments":[],
			"stepKinds":["search"],
			"stepSubjects":["pattern .gitignore CONTEXT* setup.sh"],
			"stepDetails":[{"type":"search","query":"pattern","targets":[".gitignore","CONTEXT*","setup.sh"]}]
		}
	}}`)
	// 2. Multi-file read with common directory and line ranges uses Kind=="reads"
	//    so paint.go brace-compacts .codex/{A,B}.md and keeps 1:20.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"read-1","type":"commandExecution",
		"command":"mcat .codex/A.md 1:20 .codex/B.md",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,
		"display":{
			"script":"mcat .codex/A.md 1:20 .codex/B.md",
			"segments":[],
			"stepKinds":["read"],
			"stepSubjects":[".codex/A.md .codex/B.md"],
			"stepDetails":[{"type":"reads","targets":[{"path":".codex/A.md","ranges":["1:20"]},{"path":".codex/B.md","ranges":[]}]}]
		}
	}}`)
	// 3. Compound command retains exitCode, failed tone, duration, and output tail
	//    without rendering a synthetic "combined output" row.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"compound-1","type":"commandExecution",
		"command":"cat a.txt && false",
		"cwd":"/tmp/ws","status":"failed","exitCode":7,"durationMs":340,
		"aggregatedOutput":"line 1\nline 2\nboom\n",
		"display":{
			"script":"cat a.txt && false",
			"segments":["cat a.txt","false"],
			"stepKinds":["read","run"],
			"stepSubjects":["a.txt",null],
			"stepDetails":[{"type":"reads","targets":[{"path":"a.txt","ranges":[]}]},null]
		}
	}}`)
	// 4. VCS diff shortstat and python interpreter + timeout enrichment.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"vcs-1","type":"commandExecution",
		"command":"git diff --shortstat",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,
		"aggregatedOutput":" 2 files changed, 10 insertions(+), 3 deletions(-)\n"
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"py-1","type":"commandExecution",
		"command":"timeout 30s python3 -c 'print(1)'",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,"aggregatedOutput":"1\n"
	}}`)

	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 5
	})

	searchVal := ev.Frame.Main.Entries[0].Values[0]
	if searchVal.Verb != "Search" || searchVal.Failed || !searchVal.NoMatch() {
		t.Fatalf("expected non-failed Search NoMatch, got %+v", searchVal)
	}
	readVal := ev.Frame.Main.Entries[1].Values[0]
	if readVal.Kind != "reads" || len(readVal.Reads) != 2 || len(readVal.Reads[0].Ranges) != 1 || readVal.Reads[0].Ranges[0] != "1:20" {
		t.Fatalf("expected structured reads with range 1:20, got %+v", readVal)
	}
	compoundVals := ev.Frame.Main.Entries[2].Values
	if len(compoundVals) != 2 {
		t.Fatalf("expected 2 published compound step rows (no synthetic combined output row), got %d", len(compoundVals))
	}
	lastStep := compoundVals[1]
	if !lastStep.Failed || !lastStep.Exited || lastStep.ExitCode != 7 || lastStep.Duration != 340*time.Millisecond || lastStep.Output != 1 || len(lastStep.Tail) == 0 {
		t.Fatalf("compound final step lost invocation outcomes: %+v", lastStep)
	}
	vcsVal := ev.Frame.Main.Entries[3].Values[0]
	if !vcsVal.VCS() || len(vcsVal.Changes) == 0 || !vcsVal.Changes[0].Footer || vcsVal.Changes[0].Added != 10 || vcsVal.Changes[0].Removed != 3 {
		t.Fatalf("expected parsed VCS shortstat footer, got %+v", vcsVal)
	}
	pyVal := ev.Frame.Main.Entries[4].Values[0]
	if !strings.Contains(pyVal.Label, "python3") || len(pyVal.Timeouts) == 0 {
		t.Fatalf("expected python3 interpreter styling and timeout badge, got %+v", pyVal)
	}

	rendered := strings.Join(f.rows(ev, 100, 30), "\n")
	plain := ansi.Strip(rendered)
	for _, want := range []string{"Search", "pattern", "0 results", ".codex/{A.md L1–20,B.md}", "exit 7", "+10 -3", "python3"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("rendered transcript missing %q:\n%s", want, plain)
		}
	}
	if strings.Contains(plain, "combined output") {
		t.Fatalf("synthetic combined output row should not appear in transcript:\n%s", plain)
	}

	// Failed `find` exiting 1 (e.g. missing dir with stderr redirected) stays Failed,
	// and `git status -sb` skips `## branch` header lines.
	if rows := activity.ParseVCSOutput("git status -sb", "## main...origin/main\n"); len(rows) != 0 {
		t.Fatalf("expected git status -sb branch header ignored, got %+v", rows)
	}
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"find-err","type":"commandExecution",
		"command":"find missing-dir -name '*.rs' 2>/dev/null",
		"cwd":"/tmp/ws","status":"failed","exitCode":1,"aggregatedOutput":"",
		"display":{
			"script":"find missing-dir -name '*.rs' 2>/dev/null",
			"segments":[],
			"stepKinds":["search"],
			"stepSubjects":["*.rs missing-dir"],
			"stepDetails":[{"type":"search","query":"*.rs","targets":["missing-dir"]}]
		}
	}}`)
	evFind := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 6
	})
	findVal := evFind.Frame.Main.Entries[5].Values[0]
	if !findVal.Failed || findVal.NoMatch() {
		t.Fatalf("expected failed find exit 1 to stay Failed (not NoMatch), got %+v", findVal)
	}
	// Quoted grep-family executable ("rg") exiting 1 with empty output is still NoMatch.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"quoted-rg","type":"commandExecution",
		"command":"\"rg\" nonexistent_needle AGENTS.md",
		"cwd":"/tmp/ws","status":"failed","exitCode":1,"aggregatedOutput":"",
		"display":{
			"script":"\"rg\" nonexistent_needle AGENTS.md",
			"segments":[],
			"stepKinds":["search"],
			"stepSubjects":["nonexistent_needle AGENTS.md"],
			"stepDetails":[{"type":"search","query":"nonexistent_needle","targets":["AGENTS.md"]}]
		}
	}}`)
	evQuoted := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 7
	})
	quotedVal := evQuoted.Frame.Main.Entries[6].Values[0]
	if quotedVal.Failed || !quotedVal.NoMatch() {
		t.Fatalf("expected quoted \"rg\" exit 1 to be non-failed NoMatch, got %+v", quotedVal)
	}
	// Project-local ./tools/rg, literal "pipefail" queries, and two-stage search pipelines ending in grep treat exit 1 as NoMatch.
	if !directSearchExitOneIsNoMatch("./tools/rg needle AGENTS.md") {
		t.Fatal("expected project-local ./tools/rg to treat exit 1 as NoMatch")
	}
	if !directSearchExitOneIsNoMatch("rg -F 'pipefail' README.md") {
		t.Fatal("expected standalone rg searching for literal pipefail to treat exit 1 as NoMatch")
	}
	if directSearchExitOneIsNoMatch("set -o pipefail\nfind missing | grep foo") {
		t.Fatal("expected pipefail pipeline not to treat exit 1 as NoMatch")
	}
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"pipe-grep","type":"commandExecution",
		"command":"grep -F missing AGENTS.md | grep -F also_missing",
		"cwd":"/tmp/ws","status":"failed","exitCode":1,"aggregatedOutput":"",
		"display":{
			"script":"grep -F missing AGENTS.md | grep -F also_missing",
			"segments":[],
			"stepKinds":["search"],
			"stepSubjects":["missing AGENTS.md"],
			"stepDetails":[{"type":"search","query":"missing","targets":["AGENTS.md"]}]
		}
	}}`)
	evPipe := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 8
	})
	pipeVal := evPipe.Frame.Main.Entries[7].Values[0]
	if pipeVal.Failed || !pipeVal.NoMatch() {
		t.Fatalf("expected empty search pipeline ending in grep exit 1 to be NoMatch, got %+v", pipeVal)
	}
}

func TestDirectNativeIssue114WebSearchHooksAndImageGeneration(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-1","type":"webSearch","query":"mekugi native runtime",
		"action":{"type":"search","query":"mekugi native runtime"},
		"results":[{"title":"Result 1"},{"title":"Result 2"}]
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-empty","type":"webSearch","query":""
	}}`)
	f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
		"id":"hk-ok","eventName":"PreToolUse","handlerType":"command","executionMode":"sync",
		"sourcePath":"/tmp/ws/hooks/ok.sh","command":"/tmp/ws/hooks/ok.sh","status":"completed",
		"startedAt":1700000000,"durationMs":10,"entries":[]
	}}`)
	f.notify("hook/started", `{"threadId":"thr-main","turnId":"turn-1","run":{
		"id":"hk-1","eventName":"PreToolUse","handlerType":"command","executionMode":"sync",
		"sourcePath":"/tmp/ws/hooks/check.sh","command":"/tmp/ws/hooks/check.sh","status":"running","startedAt":1700000000,"entries":[]
	}}`)
	f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
		"id":"hk-1","eventName":"PreToolUse","handlerType":"command","executionMode":"sync",
		"sourcePath":"/tmp/ws/hooks/check.sh","command":"/tmp/ws/hooks/check.sh","status":"failed","statusMessage":"policy denied",
		"startedAt":1700000000,"durationMs":45,"entries":[{"kind":"error","text":"blocked by guard"}]
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"img-1","type":"imageGeneration","status":"completed",
		"revisedPrompt":"clean architecture diagram","savedPath":"/tmp/ws/out.png"
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"mcp-1","type":"mcpToolCall","server":"github","tool":"list_prs","status":"completed",
		"durationMs":120,"arguments":{"repo":"mekugi"},"result":{"content":[{"type":"text","text":"PR #114 open"}]}
	}}`)

	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 6
	})

	ws := ev.Frame.Main.Entries[0].Values[0]
	if ws.Verb != "Web Search" || ws.Results == nil || *ws.Results != 2 {
		t.Fatalf("unexpected webSearch projection: %+v", ws)
	}
	wsEmpty := ev.Frame.Main.Entries[1].Values[0]
	if wsEmpty.Verb != "Web Search" {
		t.Fatalf("empty webSearch must still render Web Search verb, got %+v", wsEmpty)
	}
	okHookEntry := ev.Frame.Main.Entries[2]
	if okHookEntry.Kind != "hook" || okHookEntry.Values[0].Hook == nil || okHookEntry.Values[0].Failed {
		t.Fatalf("unexpected completed hook projection: %+v", okHookEntry)
	}
	hookEntry := ev.Frame.Main.Entries[3]
	if hookEntry.Kind != "hook" || hookEntry.Values[0].Hook == nil || !hookEntry.Values[0].Failed {
		t.Fatalf("unexpected failed hook projection: %+v", hookEntry)
	}
	imgVal := ev.Frame.Main.Entries[4].Values[0]
	if imgVal.Verb != "Generate" || imgVal.Path != "out.png" {
		t.Fatalf("unexpected imageGeneration projection: %+v", imgVal)
	}
	mcpVal := ev.Frame.Main.Entries[5].Values[0]
	if mcpVal.Verb != "MCP" || !strings.Contains(mcpVal.Label, "github/list_prs") || mcpVal.Output != 1 {
		t.Fatalf("unexpected mcpToolCall projection: %+v", mcpVal)
	}

	// Expansion == 0 hides routine completed hooks while keeping failed hooks and their output visible.
	compactPlain := ansi.Strip(strings.Join(f.rows(ev, 110, 36), "\n"))
	if strings.Contains(compactPlain, "hooks/ok.sh") {
		t.Fatalf("expected completed hook row hidden in Expansion == 0:\n%s", compactPlain)
	}
	for _, want := range []string{"Hook Failed", "hooks/check.sh", "blocked by guard"} {
		if !strings.Contains(compactPlain, want) {
			t.Fatalf("expected failed hook %q in Expansion == 0:\n%s", want, compactPlain)
		}
	}
	f.client.renderer.terminal.Transcript.ToggleExpansion()
	f.client.renderer.terminal.Transcript.ToggleExpansion()
	plain := ansi.Strip(strings.Join(f.rows(ev, 110, 36), "\n"))
	for _, want := range []string{"Web Search", "mekugi native runtime", "2 results", "Hook Ran", "hooks/ok.sh", "Hook Failed", "PreToolUse", "Generate", "out.png", "MCP", "github/list_prs", "PR #114 open"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("expanded transcript missing %q:\n%s", want, plain)
		}
	}
}

func TestDirectNativeIssue114LivePreviewCompletionAndShellChanges(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"inProgress","items":[]}}`)
	renderer := &f.client.renderer
	renderer.terminal.Width, renderer.terminal.Height = 120, 42
	publish := func(at time.Time, call string, complete bool, file nativeFileChange) {
		t.Helper()
		f.livePatch(call, complete, file)
		ev := f.await(func(ev sessionapi.NativeEvent) bool {
			for _, edit := range ev.Frame.Live {
				if edit.Complete == complete && len(edit.Files) == 1 && edit.Files[0].Diff == file.reviewFile().Diff {
					return true
				}
			}
			return false
		})
		renderer.update(ev.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, at)
	}
	now := time.Date(2026, 4, 1, 12, 0, 0, 0, time.UTC)
	file := nativeFileChange{Path: "foo.go", Kind: nativePatchKind{Type: "add"}, Diff: "package ma\n"}
	publish(now, "call-1", false, file)
	if rows := f.liveRows(now.Add(299 * time.Millisecond)); strings.Contains(rows, "LIVE ·") {
		t.Fatalf("edit flashed before reveal:\n%s", rows)
	}
	if rows := f.liveRows(now.Add(300 * time.Millisecond)); !strings.Contains(rows, "+package ma") {
		t.Fatalf("missing visible edit:\n%s", rows)
	}
	second := nativeFileChange{Path: "bar.go", Kind: file.Kind, Diff: "short edit\n"}
	publish(now.Add(320*time.Millisecond), "call-2", false, second)
	if rows := f.liveRows(now.Add(330 * time.Millisecond)); strings.Contains(rows, "bar.go") {
		t.Fatalf("same-caller sibling bypassed reveal:\n%s", rows)
	}
	publish(now.Add(340*time.Millisecond), "call-2", true, second)
	completed := now.Add(400 * time.Millisecond)
	file.Diff = "package main\n"
	publish(completed, "call-1", true, file)
	checkHeld := func(at time.Time) {
		t.Helper()
		if rows := f.liveRows(at); !strings.Contains(rows, "+package main") || !strings.Contains(rows, "· preview") || strings.Contains(rows, "bar.go") {
			t.Fatalf("expected only the previously visible edit to settle:\n%s", rows)
		}
	}
	checkHeld(completed)
	second.Diff = "withdrawing sibling\n"
	publish(completed.Add(100*time.Millisecond), "call-3", false, second)
	if rows := f.liveRows(completed.Add(400 * time.Millisecond)); !strings.Contains(rows, "withdrawing sibling") || !strings.Contains(rows, "+package main") {
		t.Fatalf("expected two independent previews:\n%s", rows)
	}
	f.livePatch("call-3", false)
	withdrawn := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Live) == 2 })
	at := completed.Add(410 * time.Millisecond)
	renderer.update(withdrawn.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, at)
	checkHeld(at)
	publish(completed.Add(time.Second), "call-1", true, file)
	checkHeld(completed.Add(1499 * time.Millisecond))
	if rows := f.liveRows(completed.Add(1500 * time.Millisecond)); strings.Contains(rows, "LIVE ·") {
		t.Fatalf("repeated completion extended the hold:\n%s", rows)
	}
	second.Diff = "running sibling\n"
	publish(completed.Add(2*time.Second), "call-3", false, second)
	if rows := f.liveRows(completed.Add(3 * time.Second)); !strings.Contains(rows, "running sibling") || strings.Contains(rows, "foo.go") {
		t.Fatalf("expired completion returned with another edit:\n%s", rows)
	}
}

func TestDirectNativeIssue114StatusNonBlockingAndExpansionSettle(t *testing.T) {
	// Verify Settle() collapses completed output after OutputDebounce and ExpireFlash() clears flash.
	base := time.Date(2026, 4, 1, 12, 0, 0, 0, time.UTC)
	now := base
	v := activityui.NewView()
	v.Conversation = true
	v.Clock = func() time.Time { return now }
	v.Update(&activity.Publication{
		LastSeq: 2,
		Entries: []activity.Entry{
			{
				Seq: 1, Kind: "tool", Agent: "/root", Observed: base, Completed: base, OutputComplete: true,
				Outputs: map[int]int{1: 1},
				Values: []activity.Value{{
					Output: 1, Exited: true, Tail: []string{"line 1", "line 2", "line 3"},
					Content: activityfeed.Content{Kind: "op", Verb: "Run", Code: "echo hi"},
				}},
			},
			{
				Seq: 2, Kind: "assistant", Agent: "/root", Observed: base.Add(time.Second),
				Text: "done", Values: []activity.Value{{Content: activityfeed.Content{Kind: "final", Body: "done"}}},
			},
		},
	}, activityui.Display{})
	if activityui.Settle(base.Add(2*time.Second), v) {
		t.Fatal("Settle collapsed before OutputDebounce elapsed")
	}
	if !activityui.Settle(base.Add(time.Second+activityui.OutputDebounce), v) {
		t.Fatal("Settle did not collapse completed output after OutputDebounce")
	}

	v.FlashQuestion = 1
	v.FlashUntil = base.Add(700 * time.Millisecond)
	if v.ExpireFlash(base.Add(500 * time.Millisecond)) {
		t.Fatal("ExpireFlash cleared flash before expiry")
	}
	if !v.ExpireFlash(base.Add(700*time.Millisecond)) || v.FlashQuestion != 0 {
		t.Fatal("ExpireFlash did not clear expired question flash")
	}

	// Verify /status opens immediately even when account/read blocks.
	socket := filepath.Join(shortTempDir(t), "status-nonblock.sock")
	server := startMockNativeAppServer(t, socket)
	releaseAccount := make(chan struct{})
	t.Cleanup(func() { close(releaseAccount) })
	server.mu.Lock()
	server.overrides["account/read"] = func(jsontext.Value) any {
		<-releaseAccount
		return jsontext.Value(`{"account":{"type":"chatgpt","email":"fast@example.com","planType":"plus"}}`)
	}
	server.mu.Unlock()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	defer func() { _ = conn.Close() }()
	start := time.Now()
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{Command: new("/status")}); err != nil {
		t.Fatalf("/status: %v", err)
	}
	if elapsed := time.Since(start); elapsed > 250*time.Millisecond {
		t.Fatalf("/status blocked for %v while account/read was pending", elapsed)
	}
	immediate := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Panel != nil && len(ev.Frame.View.Panel.Fields) > 0
	})
	hasLoading := false
	for _, field := range immediate.Frame.View.Panel.Fields {
		if field.Group == "Account" && strings.Contains(field.Value, "Loading") {
			hasLoading = true
		}
	}
	if !hasLoading {
		t.Fatalf("expected immediate /status panel to show loading account placeholder, got %+v", immediate.Frame.View.Panel.Fields)
	}
}

func TestUISnapshotNativeExpansionLevels(t *testing.T) {
	f := newNativeParitySnapshot(t)
	// Multi-section reasoning, globbed search, multi-file read + skill,
	// single & compound commands with output, hook, MCP call, and final answer.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"reason-1","type":"reasoning",
		"summary":[
			"**Checking parser**\n\nInspecting glob handling and compound command outcomes.",
			"**Verifying disclosure**\n\nConfirming settled commands collapse in level 1 and expand in level 2."
		],
		"content":[]
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"search-1","type":"commandExecution",
		"command":"rg -n 'pattern' --glob '!*.lock' .gitignore CONTEXT*",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,
		"aggregatedOutput":".gitignore:1:pattern\nCONTEXT.md:4:pattern\n",
		"display":{
			"script":"rg -n 'pattern' --glob '!*.lock' .gitignore CONTEXT*",
			"segments":[],
			"stepKinds":["search"],
			"stepSubjects":["pattern .gitignore CONTEXT*"],
			"stepDetails":[{"type":"search","query":"pattern","targets":[".gitignore","CONTEXT*"]}]
		}
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"skill-1","type":"commandExecution",
		"command":"skills-mgr get demo/SKILL.md",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,
		"aggregatedOutput":"# Demo Skill\nUse native projection.\n",
		"display":{
			"script":"skills-mgr get demo/SKILL.md",
			"segments":[],
			"stepKinds":["skill"],
			"stepSubjects":["demo/SKILL.md"],
			"stepDetails":[{"type":"reads","targets":[{"path":"demo/SKILL.md","ranges":[]}]}]
		}
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"single-cmd","type":"commandExecution",
		"command":"echo step-one",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,"durationMs":40,
		"aggregatedOutput":"alpha\nbeta\ngamma\ndelta\n"
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"compound-cmd","type":"commandExecution",
		"command":"cat .codex/A.md .codex/B.md && go test ./...",
		"cwd":"/tmp/ws","status":"failed","exitCode":1,"durationMs":340,
		"aggregatedOutput":"line 1\nline 2\nline 3\nline 4\nFAIL ./pkg\n",
		"display":{
			"script":"cat .codex/A.md .codex/B.md && go test ./...",
			"segments":["cat .codex/A.md .codex/B.md","go test ./..."],
			"stepKinds":["read","run"],
			"stepSubjects":[".codex/A.md .codex/B.md",null],
			"stepDetails":[{"type":"reads","targets":[{"path":".codex/A.md","ranges":[]},{"path":".codex/B.md","ranges":[]}]},null]
		}
	}}`)
	f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
		"id":"hk-1","eventName":"PreToolUse","handlerType":"command","executionMode":"sync",
		"sourcePath":"/tmp/ws/hooks/check.sh","status":"completed",
		"startedAt":1700000000,"durationMs":15,"entries":[{"kind":"context","text":"allowed"}]
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"mcp-1","type":"mcpToolCall","server":"github","tool":"list_prs","status":"completed",
		"durationMs":120,"arguments":{"repo":"mekugi"},"result":{"content":[{"type":"text","text":"PR #114 open\nAll checks green"}]}
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"answer","type":"agentMessage","phase":"final_answer","text":"Done checking disclosure."
	}}`)

	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 8
	})

	// Stamp deterministic timestamps with final answer 1s after commands so Settle()
	// collapses settled outputs after OutputDebounce (5s) just like the live 33ms tick.
	base := time.Date(2023, 11, 14, 22, 15, 0, 0, time.Local)
	normalize := func(pub *activity.Publication) *activity.Publication {
		if pub == nil {
			return nil
		}
		fixed := *pub
		fixed.Entries = slices.Clone(pub.Entries)
		for i := range fixed.Entries {
			at := base
			if i == len(fixed.Entries)-1 {
				at = base.Add(time.Second)
			}
			fixed.Entries[i].Observed = at
			if !fixed.Entries[i].Completed.IsZero() {
				fixed.Entries[i].Completed = at
			}
		}
		return &fixed
	}
	ev.Frame.Main = normalize(ev.Frame.Main)
	if ev.Frame.Agents != nil {
		ev.Frame.Agents = normalize(ev.Frame.Agents)
	}

	renderer := &f.client.renderer
	renderer.terminal.Width, renderer.terminal.Height = 96, 48
	settledAt := base.Add(time.Second + activityui.OutputDebounce)
	renderLevel := func(at time.Time) string {
		for range 4 {
			f.client.accept(ev)
			f.client.refresh(at)
			activityui.Settle(at, renderer.terminal.Transcript, renderer.terminal.Agents)
			rendered, err := renderer.render(f.ctx, io.Discard, at, "0.172.0")
			if err != nil {
				t.Fatal(err)
			}
			if len(rendered.Demands) == 0 {
				return strings.Join(rendered.Rows, "\n")
			}
			demands := rendered.Demands
			f.send(sessionapi.NativeOperation{Output: &sessionapi.NativeOutputDemand{Demands: demands}})
			ev = f.await(func(next sessionapi.NativeEvent) bool {
				return slices.ContainsFunc(next.Frame.MainOutput, func(result activity.OutputResult) bool {
					return result.Demand == demands[0]
				})
			})
			ev.Frame.Main = normalize(ev.Frame.Main)
			if ev.Frame.Agents != nil {
				ev.Frame.Agents = normalize(ev.Frame.Agents)
			}
		}
		t.Fatal("unresolved output demands during expansion snapshot")
		return ""
	}

	// Level 0 (compact default view) after Settle.
	level0 := renderLevel(settledAt)
	uisnapshot.Assert(t, "testdata/snapshots/native-parity-expansion-0-compact.txt", level0)

	// Level 1 (first ctrl+e: expands reasoning and hooks, keeps settled outputs collapsed).
	renderer.terminal.Transcript.ToggleExpansion()
	level1 := renderLevel(settledAt)
	uisnapshot.Assert(t, "testdata/snapshots/native-parity-expansion-1-events.txt", level1)

	// Level 2 (second ctrl+e: expands full retained command, skill, compound, and MCP outputs).
	renderer.terminal.Transcript.ToggleExpansion()
	level2 := renderLevel(settledAt)
	uisnapshot.Assert(t, "testdata/snapshots/native-parity-expansion-2-all.txt", level2)

	if level0 == level1 || level1 == level2 {
		t.Fatalf("expected Expansion 0, 1, and 2 to render distinctly")
	}
}

func TestUISnapshotNativeWebSearchReplay(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-before","type":"commandExecution","command":"echo before","status":"completed","exitCode":0
	}}`)
	// Sparse item/started before completion must render visible Web Search, never a bare connector.
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-1","type":"webSearch","query":""
	}}`)
	started := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2
	})
	f.assert("websearch-started", started, 96, 14)

	// Complete findInPage with opaque results plus openPage, multi-query search, and following command.
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-1","type":"webSearch","query":"find pattern",
		"action":{"type":"findInPage","pattern":"CompletionHold","url":"https://example.com/docs"},
		"results":[{"a":1},{"a":2},{"a":3},{"a":4}]
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-2","type":"webSearch","query":"",
		"action":{"type":"openPage","url":"https://example.com/spec"}
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"ws-3","type":"webSearch","query":"",
		"action":{"type":"search","queries":["mekugi","codex protocol"]}
	}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-after","type":"commandExecution","command":"echo after","status":"completed","exitCode":0
	}}`)
	completed := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 5 &&
			len(ev.Frame.Main.Entries[1].Values) > 0 && ev.Frame.Main.Entries[1].Values[0].Results != nil
	})
	f.assert("websearch-completed", completed, 96, 16)
}

func TestUISnapshotDirectNativeStatusUnclipped(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.send(sessionapi.NativeOperation{Command: new("/status")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		p := ev.Frame.View.Panel
		return p != nil &&
			slices.ContainsFunc(p.Fields, func(row sessionpresentation.StatusField) bool {
				return row.Group == "Account" && row.Label == "Usage details"
			}) &&
			slices.ContainsFunc(p.Fields, func(row sessionpresentation.StatusField) bool {
				return row.Group == "Usage" && strings.Contains(row.Label, "5h limit")
			})
	})
	// Tall frame so Usage (scalars then bars) and Account (including Usage details) are all unclipped.
	f.assert("status-unclipped", ev, 110, 44)
}

func TestDirectNativeProjectionFsReadFileAsRead(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"code-mode-read:1","type":"commandExecution",
		"command":"fs.readFile README.md /tmp/ws/src/lib.rs",
		"cwd":"/tmp/ws","status":"completed","exitCode":0,
		"display":{
			"script":"fs.readFile README.md /tmp/ws/src/lib.rs",
			"segments":[],
			"stepKinds":["read"],
			"stepSubjects":["README.md /tmp/ws/src/lib.rs"],
			"stepDetails":[{"type":"reads","targets":[{"path":"README.md","ranges":[]},{"path":"/tmp/ws/src/lib.rs","ranges":[]}]}]
		}
	}}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	val := ev.Frame.Main.Entries[0].Values[0]
	if val.Verb != "Read" || val.Kind != "reads" || len(val.Reads) != 2 {
		t.Fatalf("expected Read entry with 2 targets, got %+v", val)
	}
	if val.Reads[0].Path != "README.md" || val.Reads[1].Path != "src/lib.rs" || val.Reads[0].NonFile || val.Reads[1].NonFile {
		t.Fatalf("expected workspace-relative file reads, got %+v", val.Reads)
	}
	if val.DetailCode != "fs.readFile README.md /tmp/ws/src/lib.rs" {
		t.Fatalf("unexpected DetailCode %q", val.DetailCode)
	}
}

func TestDirectNativeProjectionStopHookRunAndLegacyHookPrompt(t *testing.T) {
	t.Run("live blocking stop hook shows command and output and preserves repeated runs", func(t *testing.T) {
		f := newNativeParitySnapshot(t)
		f.notify("hook/started", `{"threadId":"thr-main","turnId":"turn-1","run":{
			"id":"stop:0:/home/yusing/.codex/hooks.json","eventName":"Stop","handlerType":"command","executionMode":"sync",
			"sourcePath":"/home/yusing/.codex/hooks.json","command":"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"status":"running","startedAt":1700000000,"entries":[]
		}}`)
		f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
			"id":"stop:0:/home/yusing/.codex/hooks.json","eventName":"Stop","handlerType":"command","executionMode":"sync",
			"sourcePath":"/home/yusing/.codex/hooks.json","command":"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"status":"blocked","startedAt":1700000000,"durationMs":18,
			"entries":[{"kind":"feedback","text":"Task file has unfinished lines: step-1"}]
		}}`)
		f.notify("hook/started", `{"threadId":"thr-main","turnId":"turn-1","run":{
			"id":"stop:0:/home/yusing/.codex/hooks.json","eventName":"Stop","handlerType":"command","executionMode":"sync",
			"sourcePath":"/home/yusing/.codex/hooks.json","command":"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"status":"running","startedAt":1700000005,"entries":[]
		}}`)
		f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
			"id":"stop:0:/home/yusing/.codex/hooks.json","eventName":"Stop","handlerType":"command","executionMode":"sync",
			"sourcePath":"/home/yusing/.codex/hooks.json","command":"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"status":"blocked","startedAt":1700000005,"durationMs":15,
			"entries":[{"kind":"feedback","text":"Task file still has unfinished lines: step-2"}]
		}}`)

		ev := f.await(func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2 &&
				!ev.Frame.Main.Entries[0].Running && !ev.Frame.Main.Entries[1].Running
		})
		plain := ansi.Strip(strings.Join(f.rows(ev, 140, 36), "\n"))
		for _, want := range []string{
			"Hook Blocked",
			"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"Task file has unfinished lines: step-1",
			"Task file still has unfinished lines: step-2",
		} {
			if !strings.Contains(plain, want) {
				t.Fatalf("missing %q in Expansion == 0 output:\n%s", want, plain)
			}
		}
	})

	t.Run("hydrated hookRun item matches live and legacy hookPrompt renders as Hook Blocked", func(t *testing.T) {
		f := newNativeParitySnapshot(t)
		f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
			"id":"hook:stop:0:/home/yusing/.codex/hooks.json:1",
			"type":"hookRun",
			"run":{
				"id":"stop:0:/home/yusing/.codex/hooks.json",
				"eventName":"Stop",
				"handlerType":"command",
				"executionMode":"sync",
				"scope":"turn",
				"sourcePath":"/home/yusing/.codex/hooks.json",
				"source":"user",
				"displayOrder":0,
				"status":"blocked",
				"statusMessage":null,
				"command":"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
				"startedAt":1700000000,
				"completedAt":1700000001,
				"durationMs":18,
				"entries":[{"kind":"feedback","text":"Hydrated gate output"}]
			}
		}}`)
		f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
			"id":"legacy-hook-prompt",
			"type":"hookPrompt",
			"fragments":[{"text":"Legacy stop gate output","hookRunId":"stop:0:/home/yusing/.codex/hooks.json"}]
		}}`)

		ev := f.await(func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2
		})
		for i, entry := range ev.Frame.Main.Entries {
			if entry.Kind != "hook" || entry.Values[0].Hook == nil || entry.Values[0].Hook.Status != "blocked" {
				t.Fatalf("entry %d expected blocked hook, got %+v", i, entry)
			}
		}
		plain := ansi.Strip(strings.Join(f.rows(ev, 140, 36), "\n"))
		if strings.Contains(plain, "hookPrompt") {
			t.Fatalf("unexpected raw hookPrompt label in output:\n%s", plain)
		}
		for _, want := range []string{
			"Hook Blocked",
			"/home/yusing/.codex/hooks/bin/ledger_stop_gate",
			"Hydrated gate output",
			"/home/yusing/.codex/hooks.json",
			"Legacy stop gate output",
		} {
			if !strings.Contains(plain, want) {
				t.Fatalf("missing %q in hydrated/legacy hook output:\n%s", want, plain)
			}
		}
	})
}
