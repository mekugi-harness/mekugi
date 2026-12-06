package launch

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
)

func TestDirectNativeSubagentSwitchInPlaceNavigationAndStreaming(t *testing.T) {
	mainWorkspace := t.TempDir()
	childWorkspace := t.TempDir()
	grandWorkspace := t.TempDir()
	if err := os.WriteFile(filepath.Join(childWorkspace, "child.txt"), []byte("hello from child worktree\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	socket := filepath.Join(shortTempDir(t), "subagent-switch.sock")
	server := startMockNativeAppServer(t, socket)
	unsubscribed := make(chan string, 8)
	server.mu.Lock()
	server.overrides["thread/unsubscribe"] = func(raw jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(raw, &req) == nil && req.ThreadID != "" {
			unsubscribed <- req.ThreadID
		}
		return map[string]any{"status": "unsubscribed"}
	}
	server.overrides["thread/start"] = func(jsontext.Value) any {
		return map[string]any{
			"thread": map[string]any{
				"id": "thr-main", "cwd": mainWorkspace, "name": "Root Session",
				"tokenUsage": map[string]any{
					"total": map[string]any{"totalTokens": 1200, "inputTokens": 900, "outputTokens": 300},
					"last":  map[string]any{"totalTokens": 1200}, "modelContextWindow": 200000,
				},
			},
			"model": "gpt-5", "reasoningEffort": "high", "serviceTier": "priority",
		}
	}
	server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return map[string]any{
			"data": []map[string]any{
				{
					"id": "thr-main", "cwd": mainWorkspace, "agentRole": "root",
					"model": "gpt-5", "reasoningEffort": "high", "serviceTier": "priority",
					"status": map[string]any{"type": "idle"},
				},
				{
					"id": "thr-child", "parentThreadId": "thr-main", "cwd": childWorkspace, "agentRole": "explorer",
					"model": "gpt-5-mini", "reasoningEffort": "low",
					"source": map[string]any{"subAgent": map[string]any{"thread_spawn": map[string]any{
						"parent_thread_id": "thr-main", "depth": 1, "agent_path": "/root/explorer-1",
					}}},
					"status": map[string]any{"type": "active"},
					"extra":  map[string]any{"skills": []string{"review-pr"}},
				},
				{
					"id": "thr-grandchild", "parentThreadId": "thr-child", "cwd": grandWorkspace, "agentRole": "worker",
					"model": "gpt-5-nano", "reasoningEffort": "minimal",
					"source": map[string]any{"subAgent": map[string]any{"thread_spawn": map[string]any{
						"parent_thread_id": "thr-child", "depth": 2, "agent_path": "/root/explorer-1/helper-2",
					}}},
					"status": map[string]any{"type": "active"},
				},
				{
					"id": "thr-retained", "parentThreadId": "thr-main", "cwd": mainWorkspace, "agentRole": "explorer",
					"model": "gpt-5-mini", "reasoningEffort": "medium",
					"source": map[string]any{"subAgent": map[string]any{"thread_spawn": map[string]any{
						"parent_thread_id": "thr-main", "depth": 1, "agent_path": "/root/retained-3",
					}}},
					"status": map[string]any{"type": "notLoaded"}, "agentStatus": "completed",
				},
			},
		}
	}
	childResumes := 0
	server.overrides["thread/resume"] = func(raw jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		_ = json.Unmarshal(raw, &req)
		switch req.ThreadID {
		case "thr-child":
			childResumes++
			return map[string]any{
				"thread": map[string]any{
					"id": "thr-child", "cwd": childWorkspace,
					"extra": map[string]any{"skills": []string{"review-pr"}},
					"turns": []any{map[string]any{
						"id": "child-turn-1", "status": "completed",
						"items": []any{
							map[string]any{"id": "context-preload", "type": "functionCallOutput", "namespace": "context", "name": "preload", "output": "Private context.", "sourceReceipts": []any{map[string]any{"reference": "@guide.md", "diagnostic": nil}}},
							map[string]any{"id": "exec-12345678-1234-1234-1234-123456789abc", "type": "commandExecution", "command": "echo child-run", "status": "completed", "exitCode": 0, "aggregatedOutput": "child-run\n"},
							map[string]any{"id": "code-mode-error:child-err-1", "type": "functionCallOutput", "namespace": "functions", "name": "exec", "output": "child script failure"},
							map[string]any{"id": "child-msg-1", "type": "agentMessage", "text": fmt.Sprintf("Hydrated child turn %d", childResumes)},
						},
					}},
				},
				"model": "gpt-5-mini", "reasoningEffort": "low", "cwd": childWorkspace,
			}
		case "thr-grandchild":
			return map[string]any{
				"thread": map[string]any{
					"id": "thr-grandchild", "cwd": grandWorkspace,
					"turns": []any{map[string]any{
						"id": "grand-turn-1", "status": "completed",
						"items": []any{map[string]any{"id": "grand-msg-1", "type": "agentMessage", "text": "Grandchild finding"}},
					}},
				},
				"model": "gpt-5-nano", "reasoningEffort": "minimal", "cwd": grandWorkspace,
			}
		default:
			return mockRPCError("unexpected thread/resume for " + req.ThreadID)
		}
	}
	server.overrides["thread/read"] = func(raw jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		_ = json.Unmarshal(raw, &req)
		if req.ThreadID == "thr-retained" {
			return map[string]any{
				"thread": map[string]any{
					"id": "thr-retained", "cwd": mainWorkspace,
					"model": "gpt-5-mini", "reasoningEffort": "medium",
					"turns": []any{map[string]any{
						"id": "ret-turn-1", "status": "completed",
						"items": []any{map[string]any{"id": "ret-msg-1", "type": "agentMessage", "text": "Retained child archive"}},
					}},
				},
			}
		}
		return map[string]any{"thread": map[string]any{"id": req.ThreadID, "cwd": mainWorkspace, "turns": []any{}}}
	}
	server.overrides["thread/changes/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"workspace":"","changes":[],"files":[]}`)
	}
	server.mu.Unlock()

	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	conn, err := openDirectNativeConnection(ctx, socket, mainWorkspace, nil, []string{"--yolo"}, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	defer conn.Close()

	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Family != nil && len(ev.Frame.Family.Threads) == 4 && len(ev.Frame.View.Caption.Limits) == 2
	})

	views := terminalsession.Views{ChildReplySummary: false}
	terminal := views.NewAttachment(diffrender.DarkTheme)
	terminal.Width, terminal.Height = 160, 30
	client := &nativeClient{
		connection: conn,
		renderer:   nativeClientRenderer{terminal: terminal, views: views},
	}
	client.runtime = &nativeClientRuntime{ctx: ctx, active: client, editors: make(map[[2]string]*composer.Editor)}
	client.accept(ev)

	now := time.Date(2026, 12, 1, 12, 0, 0, 0, time.Local)
	renderPlain := func() string {
		t.Helper()
		client.renderer.update(client.event.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, now)
		rendered, err := terminal.Frame.Render(ctx, terminal.FrameInput(now, "0.172.0"))
		if err != nil {
			t.Fatalf("Frame.Render: %v", err)
		}
		if len(rendered.Demands) > 0 {
			isAgent := client.event.Frame.View.Displayed.ID != client.event.Frame.View.Main.ID
			res, err := conn.Send(ctx, client.event.Target(), sessionapi.NativeOperation{
				Output: &sessionapi.NativeOutputDemand{Agent: isAgent, Demands: rendered.Demands},
			})
			if err != nil {
				t.Fatalf("satisfy output demands: %v", err)
			}
			hydrated := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.View.Version.Revision >= res.Version.Revision
			})
			client.accept(hydrated)
			client.renderer.update(client.event.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, now)
			rendered, err = terminal.Frame.Render(ctx, terminal.FrameInput(now, "0.172.0"))
			if err != nil {
				t.Fatalf("Frame.Render after hydration: %v", err)
			}
		}
		lines := make([]string, len(rendered.Rows))
		for i, row := range rendered.Rows {
			lines[i] = ansi.Strip(row)
		}
		return strings.Join(lines, "\n")
	}
	flushCalls := func() {
		t.Helper()
		calls := client.calls
		client.calls = nil
		for _, call := range calls {
			if _, err := conn.Send(ctx, call.target, call.operation); err != nil {
				t.Fatalf("conn.Send(%+v): %v", call.operation, err)
			}
		}
	}
	rpcParams := func(method string) []jsontext.Value {
		server.mu.Lock()
		defer server.mu.Unlock()
		return slices.Clone(server.params[method])
	}
	awaitUnsubscribe := func(threadID string) {
		t.Helper()
		for {
			select {
			case got := <-unsubscribed:
				if got == threadID {
					return
				}
			case <-ctx.Done():
				t.Fatalf("timed out waiting for thread/unsubscribe(%s); observed=%s", threadID, rpcParams("thread/unsubscribe"))
			}
		}
	}

	rateLimitsBefore := len(rpcParams("account/rateLimits/read"))

	// Open roster with ↓, move to explorer-1 with ↓, and select with Enter via real nativeClient.dispatch.
	_ = renderPlain()
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[B"})
	if terminal.Focus != 3 {
		t.Fatalf("expected ↓ to open roster (Focus=3), got Focus=%d", terminal.Focus)
	}
	_ = renderPlain()
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[B"})
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\r"})
	flushCalls()

	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-child" && ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) >= 2
	})
	client.accept(ev)
	terminal.Focus = 0
	screen := renderPlain()

	if got := len(rpcParams("initialize")); got != 1 {
		t.Fatalf("subagent switch dialed a new connection (initialize=%d)", got)
	}
	if got := len(rpcParams("account/rateLimits/read")); got != rateLimitsBefore {
		t.Fatalf("subagent switch called account/rateLimits/read (before=%d after=%d)", rateLimitsBefore, got)
	}
	resumes := rpcParams("thread/resume")
	if len(resumes) != 1 || string(resumes[0]) != `{"threadId":"thr-child"}` {
		t.Fatalf("loaded child subscription must send minimal thread/resume params, got %s", resumes)
	}
	if ev.Frame.View.Main.ID != "thr-main" || ev.Frame.View.ReadOnly != sessionpresentation.ChildDisplayed {
		t.Fatalf("unexpected child view identity: main=%q readonly=%v", ev.Frame.View.Main.ID, ev.Frame.View.ReadOnly)
	}
	if ev.Frame.View.DisplayedWorkspace != childWorkspace {
		t.Fatalf("DisplayedWorkspace = %q, want %q", ev.Frame.View.DisplayedWorkspace, childWorkspace)
	}
	if ev.Frame.View.Caption.Model != "gpt-5-mini" || ev.Frame.View.Caption.Effort != "low" || ev.Frame.View.Caption.Tier != "" {
		t.Fatalf("child caption leaked Main settings: %+v", ev.Frame.View.Caption)
	}
	for _, want := range []string{"Main", "explorer-1", "↓ roster", "↑ back to parent Main", "Attached @guide.md", "Hydrated child turn", "gpt-5-mini (low)"} {
		if !strings.Contains(screen, want) {
			t.Fatalf("child frame missing %q:\n%s", want, screen)
		}
	}

	// Stream live child notifications without clobbering Main's activeTurn/busy/usage.
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "turn/started", "params": map[string]any{
		"threadId": "thr-child", "turn": map[string]any{"id": "child-turn-2"},
	}})
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "item/started", "params": map[string]any{
		"threadId": "thr-child", "turnId": "child-turn-2",
		"item": map[string]any{"id": "child-live-msg", "type": "agentMessage", "text": ""},
	}})
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": map[string]any{
		"threadId": "thr-child", "turnId": "child-turn-2", "itemId": "child-live-msg", "delta": "Live delta from child",
	}})
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "thread/tokenUsage/updated", "params": map[string]any{
		"threadId": "thr-child",
		"tokenUsage": map[string]any{
			"total": map[string]any{"totalTokens": 500, "inputTokens": 400, "outputTokens": 100},
			"last":  map[string]any{"totalTokens": 500}, "modelContextWindow": 100000,
		},
	}})
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		if ev.Frame.Agents == nil {
			return false
		}
		for _, entry := range ev.Frame.Agents.Entries {
			if strings.Contains(entry.Text, "Live delta from child") {
				return ev.Frame.View.Caption.InputTokens == 400
			}
		}
		return false
	})
	client.accept(ev)
	if ev.Frame.Facts.Busy || ev.Frame.Facts.Usage.TotalTokens != 1200 {
		t.Fatalf("child live notifications clobbered Main busy/usage: busy=%v usage=%+v", ev.Frame.Facts.Busy, ev.Frame.Facts.Usage)
	}

	// Open details (run, file, error, skills) while viewing thr-child on the same connection.
	for _, req := range []sessionapi.NativeDetailRequest{
		{Kind: sessionapi.NativeRunDetails, Path: "mekugi:run/exec-12345678-1234-1234-1234-123456789abc", Agent: true, Displayed: ev.Frame.View.Displayed},
		{Kind: sessionapi.NativeFileDetails, Path: "child.txt", Agent: true, Displayed: ev.Frame.View.Displayed},
		{Kind: sessionapi.NativeErrorDetails, Agent: true, Displayed: ev.Frame.View.Displayed},
		{Kind: sessionapi.NativeSkillDetails, Agent: true, Caller: "/root/explorer-1", Displayed: ev.Frame.View.Displayed},
	} {
		prevID := sessionpresentation.DetailID{}
		if client.event.Frame.Details != nil {
			prevID = client.event.Frame.Details.View.ID
		}
		client.details(client.event.Frame.View.Version, req)
		flushCalls()
		ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Details != nil && ev.Frame.Details.View.ID != prevID
		})
		client.accept(ev)
		if ev.Frame.Details.Source.ID != "thr-child" {
			t.Fatalf("detail request %v resolved source %q, want thr-child", req.Kind, ev.Frame.Details.Source.ID)
		}
		if req.Kind == sessionapi.NativeFileDetails && (ev.Frame.Details.File == nil || !strings.Contains(ev.Frame.Details.File.Source, "hello from child worktree")) {
			t.Fatalf("file details did not resolve against child worktree: %+v", ev.Frame.Details.File)
		}
	}
	client.enqueue(sessionapi.NativeOperation{CloseDetails: &client.event.Frame.Details.View.ID}, nil, nil)
	flushCalls()
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.Details == nil })
	client.accept(ev)

	// ↓ from child view opens the full family roster.
	_ = renderPlain()
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[B"})
	if terminal.Focus != 3 || len(terminal.Agents.Roster()) != 4 {
		t.Fatalf("expected ↓ from child to open full roster (4 rows), got Focus=%d rows=%d", terminal.Focus, len(terminal.Agents.Roster()))
	}

	// Switch to grandchild helper-2 and verify unsubscribe(thr-child) + ↑ back to explorer-1.
	client.displayThread(sessionpresentation.Thread{ID: "thr-grandchild", Caller: "/root/explorer-1/helper-2"})
	flushCalls()
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-grandchild" && ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) == 1
	})
	client.accept(ev)
	awaitUnsubscribe("thr-child")
	terminal.Focus = 0
	grandScreen := renderPlain()
	for _, want := range []string{"↑ back to parent explorer-1", "Grandchild finding", "gpt-5-nano (minimal)"} {
		if !strings.Contains(grandScreen, want) {
			t.Fatalf("grandchild frame missing %q:\n%s", want, grandScreen)
		}
	}
	if ev.Frame.View.DisplayedWorkspace != grandWorkspace {
		t.Fatalf("grandchild DisplayedWorkspace = %q, want %q", ev.Frame.View.DisplayedWorkspace, grandWorkspace)
	}

	// ↑ from grandchild returns to parent subagent explorer-1.
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[A"})
	flushCalls()
	awaitChildHydration := func(text string) sessionapi.NativeEvent {
		t.Helper()
		return awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			if ev.Frame.View.Displayed.ID != "thr-child" || ev.Frame.Agents == nil {
				return false
			}
			for _, entry := range ev.Frame.Agents.Entries {
				if entry.Text == text {
					return true
				}
			}
			return false
		})
	}
	ev = awaitChildHydration("Hydrated child turn 2")
	client.accept(ev)
	awaitUnsubscribe("thr-grandchild")

	// ↑ from explorer-1 returns to Main.
	_ = renderPlain()
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[A"})
	flushCalls()
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-main" && ev.Frame.View.ReadOnly == sessionpresentation.Editable
	})
	client.accept(ev)
	awaitUnsubscribe("thr-child")
	if ev.Frame.View.Caption.Model != "gpt-5" || ev.Frame.View.Caption.Effort != "high" || ev.Frame.View.Caption.Tier != "priority" || ev.Frame.View.DisplayedWorkspace != mainWorkspace {
		t.Fatalf("returning to Main lost Main caption/workspace: caption=%+v ws=%q", ev.Frame.View.Caption, ev.Frame.View.DisplayedWorkspace)
	}

	// Switch back to explorer-1 and verify Ctrl-B 1 also returns to Main in-place.
	// Keep the child subscribed while it has a pending approval, then unsubscribe once resolved.
	client.displayThread(sessionpresentation.Thread{ID: "thr-child", Caller: "/root/explorer-1"})
	flushCalls()
	ev = awaitChildHydration("Hydrated child turn 3")
	client.accept(ev)
	server.send(t, map[string]any{
		"jsonrpc": "2.0", "id": "req-child-approval", "method": "item/commandExecution/requestApproval",
		"params": map[string]any{"threadId": "thr-child", "turnId": "child-turn-2", "itemId": "cmd-approval", "command": "ls"},
	})
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Approvals) == 1 && ev.Frame.Approvals[0].Thread == "thr-child"
	})
	client.accept(ev)
	_ = renderPlain()
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x02"})
	client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "1"})
	flushCalls()
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-main" && ev.Frame.View.ReadOnly == sessionpresentation.Editable
	})
	client.accept(ev)
	select {
	case id := <-unsubscribed:
		t.Fatalf("unsubscribed %q while approval was still pending", id)
	default:
	}
	server.send(t, map[string]any{
		"jsonrpc": "2.0", "method": "serverRequest/resolved",
		"params": map[string]any{"threadId": "thr-child", "requestId": "req-child-approval"},
	})
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Approvals) == 0
	})
	awaitUnsubscribe("thr-child")

	// Switch to unloaded/retained child: must call thread/read and never cold-resume via thread/resume.
	resumesBeforeRetained := len(rpcParams("thread/resume"))
	client.displayThread(sessionpresentation.Thread{ID: "thr-retained", Caller: "/root/retained-3"})
	flushCalls()
	ev = awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-retained" && ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) == 1
	})
	client.accept(ev)
	if got := len(rpcParams("thread/resume")); got != resumesBeforeRetained {
		t.Fatalf("unloaded child triggered cold thread/resume (before=%d after=%d)", resumesBeforeRetained, got)
	}

	// Exiting / detaching while viewing a child must still emit the root session ID and root usage.
	var exitOut bytes.Buffer
	if err := writeExitSummary(binding.TokenUsage(client.event.Frame.Facts.Usage), client.event.Frame.Facts.Archived, client.event.Frame.View.Main.ID, []string{"mekugi"}, "", &exitOut, false); err != nil {
		t.Fatalf("writeExitSummary: %v", err)
	}
	if !strings.Contains(exitOut.String(), "resume thr-main") || strings.Contains(exitOut.String(), "thr-retained") {
		t.Fatalf("exit summary emitted wrong thread ID:\n%s", exitOut.String())
	}
	if got := len(rpcParams("initialize")); got != 1 {
		t.Fatalf("expected single connection throughout navigation, initialize=%d", got)
	}
}

func TestDirectNativeSubagentSwitchOutOfOrderGuard(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "subagent-order.sock")
	server := startMockNativeAppServer(t, socket)
	childResumeStarted := make(chan struct{})
	releaseChildResume := make(chan struct{})
	childUnsubscribed := make(chan struct{}, 1)

	server.mu.Lock()
	server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return map[string]any{
			"data": []map[string]any{
				{"id": "thr-main", "agentRole": "root", "status": map[string]any{"type": "idle"}},
				{"id": "thr-a", "parentThreadId": "thr-main", "agentRole": "explorer", "status": map[string]any{"type": "active"}},
				{"id": "thr-b", "parentThreadId": "thr-main", "agentRole": "explorer", "status": map[string]any{"type": "active"}},
			},
		}
	}
	server.overrides["thread/resume"] = func(raw jsontext.Value) any {
		var req struct {
			ThreadID string `json:"threadId"`
		}
		_ = json.Unmarshal(raw, &req)
		if req.ThreadID == "thr-a" {
			close(childResumeStarted)
			<-releaseChildResume
			return map[string]any{
				"thread": map[string]any{
					"id": "thr-a",
					"turns": []any{map[string]any{
						"id":    "t-a",
						"items": []any{map[string]any{"id": "msg-a", "type": "agentMessage", "text": "Stale child A"}},
					}},
				},
			}
		}
		return map[string]any{
			"thread": map[string]any{
				"id": "thr-b",
				"turns": []any{map[string]any{
					"id":    "t-b",
					"items": []any{map[string]any{"id": "msg-b", "type": "agentMessage", "text": "Current child B"}},
				}},
			},
		}
	}
	server.overrides["thread/unsubscribe"] = func(raw jsontext.Value) any {
		if strings.Contains(string(raw), `"thr-a"`) {
			select {
			case childUnsubscribed <- struct{}{}:
			default:
			}
		}
		return map[string]any{"status": "unsubscribed"}
	}
	server.mu.Unlock()

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	defer conn.Close()
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Family != nil && len(ev.Frame.Family.Threads) == 3
	})

	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Display: &sessionpresentation.DisplayIntent{Thread: sessionpresentation.Thread{ID: "thr-a", Caller: "/root/a"}},
	}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-childResumeStarted:
	case <-ctx.Done():
		t.Fatal("thread/resume for thr-a did not start")
	}

	// Switch to thr-b while thr-a's resume is still in flight.
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Display: &sessionpresentation.DisplayIntent{Thread: sessionpresentation.Thread{ID: "thr-b", Caller: "/root/b"}},
	}); err != nil {
		t.Fatal(err)
	}
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-b"
	})

	close(releaseChildResume)
	select {
	case <-childUnsubscribed:
	case <-ctx.Done():
		t.Fatal("superseded child thr-a was not unsubscribed")
	}
	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-b" && ev.Frame.Agents != nil &&
			len(ev.Frame.Agents.Entries) == 1 && ev.Frame.Agents.Entries[0].Text == "Current child B"
	})
	if ev.Frame.View.Displayed.ID != "thr-b" {
		t.Fatalf("Displayed.ID = %q, want thr-b", ev.Frame.View.Displayed.ID)
	}
}

func TestDirectNativeBootstrapResumeAndForkDoNotBlockOnSlowAuxiliary(t *testing.T) {
	const resumeID = "c652ea78-b14a-40fe-8a65-0e37d6a17ddf"
	blockAuxiliary := func(server *mockNativeAppServer, release <-chan struct{}) {
		server.mu.Lock()
		defer server.mu.Unlock()
		server.overrides["account/rateLimits/read"] = func(jsontext.Value) any {
			<-release
			return map[string]any{
				"rateLimits": map[string]any{
					"limitId":   "codex",
					"primary":   map[string]any{"usedPercent": 12.0, "windowDurationMins": 300},
					"secondary": map[string]any{"usedPercent": 21.0, "windowDurationMins": 10080},
				},
			}
		}
		server.overrides["thread/inputHistory/read"] = func(jsontext.Value) any {
			<-release
			return map[string]any{
				"data": []map[string]any{{"sessionId": "s1", "text": "restored history entry"}},
			}
		}
	}

	t.Run("startup", func(t *testing.T) {
		socket := filepath.Join(shortTempDir(t), "async-start.sock")
		server := startMockNativeAppServer(t, socket)
		release := make(chan struct{})
		released := false
		defer func() {
			if !released {
				close(release)
			}
		}()
		blockAuxiliary(server, release)

		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		defer cancel()
		conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
		if err != nil {
			t.Fatalf("openDirectNativeConnection blocked or failed: %v", err)
		}
		defer conn.Close()
		awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.View.Main.ID == "thr-main"
		})
		released = true
		close(release)
		ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			return len(ev.Frame.View.Caption.Limits) == 2 && len(ev.Frame.Facts.History) == 1
		})
		if ev.Frame.Facts.History[0].Draft.Text != "restored history entry" {
			t.Fatalf("unexpected async history: %+v", ev.Frame.Facts.History)
		}
	})

	for _, tc := range []struct {
		name     string
		command  string
		wantMain string
	}{
		{"resume", "/resume " + resumeID, resumeID},
		{"fork", "/fork", "thr-side"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			socket := filepath.Join(shortTempDir(t), "async-"+tc.name+".sock")
			server := startMockNativeAppServer(t, socket)
			server.mu.Lock()
			server.overrides["thread/resume"] = func(jsontext.Value) any {
				return map[string]any{
					"thread": map[string]any{"id": resumeID, "cwd": "/tmp/ws"},
					"model":  "gpt-5", "reasoningEffort": "medium",
				}
			}
			server.mu.Unlock()

			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			defer cancel()
			conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
			if err != nil {
				t.Fatalf("openDirectNativeConnection: %v", err)
			}
			defer conn.Close()
			awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Family != nil && len(ev.Frame.View.Caption.Limits) == 2
			})

			release := make(chan struct{})
			released := false
			defer func() {
				if !released {
					close(release)
				}
			}()
			blockAuxiliary(server, release)

			if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
				Command: new(tc.command),
			}); err != nil {
				t.Fatalf("%s blocked or failed: %v", tc.command, err)
			}
			ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.View.Main.ID == tc.wantMain
			})
			if len(ev.Frame.View.Caption.Limits) != 0 {
				t.Fatalf("previous thread's limits remained visible: %+v", ev.Frame.View.Caption.Limits)
			}
			released = true
			close(release)
			awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.View.Main.ID == tc.wantMain && len(ev.Frame.View.Caption.Limits) == 2 &&
					len(ev.Frame.Facts.History) == 1 && ev.Frame.Facts.History[0].Draft.Text == "restored history entry"
			})
		})
	}
}
