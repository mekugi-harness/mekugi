package launch

import (
	"io"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
)

func renderDirectNativeText(t *testing.T, f *nativeParitySnapshot, ev sessionapi.NativeEvent, now time.Time, width, height int) string {
	t.Helper()
	f.client.renderer.terminal.Width, f.client.renderer.terminal.Height = width, height
	f.client.accept(ev)
	if dialog := f.client.renderer.terminal.Dialog; dialog != nil && dialog.View != nil {
		clock := func() time.Time { return now }
		dialog.View.Clock = clock
		dialog.View.Painter.Clock = clock
	}
	f.client.refresh(now)
	rendered, err := f.client.renderer.render(f.ctx, io.Discard, now, "0.172.0")
	if err != nil {
		t.Fatal(err)
	}
	plain := make([]string, len(rendered.Rows))
	for i, row := range rendered.Rows {
		plain[i] = ansi.Strip(row)
	}
	return strings.Join(plain, "\n")
}

func TestDirectNativeProcessesCompoundAndClassifiedCommandsAndRuntime(t *testing.T) {
	f := newNativeParitySnapshot(t)
	start := time.Unix(1700000100, 0)
	f.conn.mu.Lock()
	f.conn.now = func() time.Time { return start }
	f.conn.mu.Unlock()

	compoundCmd := "cd .worktrees/issue119 && just test-native -- -p codex-app-server"
	searchCmd := "rg -n BackgroundTerminal codex-rs/"
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-compound","type":"commandExecution","command":"`+compoundCmd+`","processId":"proc-1","status":"inProgress","cwd":"/tmp/ws",
		"display":{
			"script":"`+compoundCmd+`",
			"segments":["cd .worktrees/issue119","just test-native -- -p codex-app-server"],
			"stepKinds":["run","run"]
		}
	}}`)
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-search","type":"commandExecution","command":"`+searchCmd+`","processId":"proc-2","status":"inProgress","cwd":"/tmp/ws",
		"display":{
			"script":"`+searchCmd+`",
			"segments":["`+searchCmd+`"],
			"stepKinds":["search"],
			"stepDetails":[{"type":"search","query":"BackgroundTerminal","targets":["codex-rs/"]}]
		}
	}}`)
	f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2
	})

	f.server.mu.Lock()
	f.server.bgTerminals = []map[string]any{
		{"threadId": "thr-main", "turnId": "turn-1", "itemId": "cmd-compound", "processId": "proc-1", "command": compoundCmd, "cwd": "/tmp/ws"},
		{"threadId": "thr-main", "turnId": "turn-1", "itemId": "cmd-search", "processId": "proc-2", "command": searchCmd, "cwd": "/tmp/ws"},
	}
	f.server.mu.Unlock()

	f.send(sessionapi.NativeOperation{Command: new("/ps")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Processes && len(ev.Frame.Details.View.Pages) == 2
	})

	at := start.Add(12 * time.Second)
	selector := renderDirectNativeText(t, f, ev, at, 110, 20)
	for _, want := range []string{
		"agent · command",
		"main · " + compoundCmd,
		"main · " + searchCmd,
	} {
		if !strings.Contains(selector, want) {
			t.Fatalf("selector missing %q:\n%s", want, selector)
		}
	}

	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\r"})
	detail := renderDirectNativeText(t, f, ev, at, 110, 20)
	for _, want := range []string{
		"Status: running",
		"Runtime: 12s",
		"Caller: main",
		compoundCmd,
	} {
		if !strings.Contains(detail, want) {
			t.Fatalf("detail view missing %q:\n%s", want, detail)
		}
	}
	if got := f.client.renderer.terminal.Dialog.Document.Text; got != compoundCmd {
		t.Fatalf("empty-output copy text = %q, want %q", got, compoundCmd)
	}

	// Complete the second classified shell while viewing the first.
	f.server.mu.Lock()
	f.server.bgTerminals = f.server.bgTerminals[:1]
	f.server.mu.Unlock()
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-search","type":"commandExecution","command":"`+searchCmd+`","processId":"proc-2","status":"completed","exitCode":0,"durationMs":15000,"cwd":"/tmp/ws",
		"display":{
			"script":"`+searchCmd+`",
			"segments":["`+searchCmd+`"],
			"stepKinds":["search"],
			"stepDetails":[{"type":"search","query":"BackgroundTerminal","targets":["codex-rs/"]}]
		}
	}}`)
	f.notify("thread/backgroundTerminals/changed", `{"threadId":"thr-main"}`)
	settled := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && len(ev.Frame.Details.View.Pages) == 2 && !ev.Frame.Details.View.Pages[1].Running
	})
	afterComplete := renderDirectNativeText(t, f, settled, at.Add(3*time.Second), 110, 20)
	if !strings.Contains(afterComplete, searchCmd+" · exit 0 · 15s") {
		t.Fatalf("completion notice missing command summary:\n%s", afterComplete)
	}
}

func TestDirectNativeProcessesUntrackedFallbackRuntime(t *testing.T) {
	f := newNativeParitySnapshot(t)
	start := time.Unix(1700000200, 0)
	f.conn.mu.Lock()
	f.conn.now = func() time.Time { return start }
	f.conn.mu.Unlock()

	f.server.mu.Lock()
	f.server.bgTerminals = []map[string]any{
		{"threadId": "thr-main", "turnId": "resumed-turn", "itemId": "resumed-cmd", "processId": "proc-resumed", "command": "tail -f server.log", "cwd": "/tmp/ws"},
		{"threadId": "thr-main", "turnId": "resumed-turn", "itemId": "resumed-cmd-2", "processId": "proc-resumed-2", "command": "tail -f worker.log", "cwd": "/tmp/ws"},
	}
	f.server.mu.Unlock()

	f.send(sessionapi.NativeOperation{Command: new("/ps")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Processes && len(ev.Frame.Details.View.Pages) == 2
	})
	selector := renderDirectNativeText(t, f, ev, start.Add(7*time.Second), 90, 20)
	for _, want := range []string{
		"agent · command",
		"main · tail -f server.log",
		"main · tail -f worker.log",
	} {
		if !strings.Contains(selector, want) {
			t.Fatalf("untracked selector missing %q:\n%s", want, selector)
		}
	}
	// Enter must open detail view even when the row has no local transcript Source.
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\r"})
	detail := renderDirectNativeText(t, f, ev, start.Add(7*time.Second), 90, 20)
	for _, want := range []string{
		"Status: running",
		"Runtime: 7s",
		"Caller: main",
		"tail -f server.log",
	} {
		if !strings.Contains(detail, want) {
			t.Fatalf("untracked detail view missing %q:\n%s", want, detail)
		}
	}
	dialog := f.client.renderer.terminal.Dialog
	before, _, found := strings.Cut(detail, "[×]")
	if !found {
		t.Fatal("missing process close control")
	}
	x := ansi.StringWidth(before[strings.LastIndex(before, "\n")+1:])
	y := strings.Count(before, "\n")
	beforeCommand, _, _ := strings.Cut(detail, "tail -f server.log")
	if got := dialog.Mouse(0, 3, strings.Count(beforeCommand, "\n"), false); got.Action != 0 {
		t.Fatalf("command click returned %+v", got)
	}
	if got := dialog.Mouse(0, x, y, false); got.Action != terminalsession.DialogClose {
		t.Fatalf("close control returned %+v", got)
	}
}

func TestDirectNativeProcessesApprovalWaitExcludedAndResumeStartedAtPreserved(t *testing.T) {
	f := newNativeParitySnapshot(t)
	now := time.Unix(1700000300, 0)
	f.conn.mu.Lock()
	f.conn.now = func() time.Time { return now }
	f.conn.mu.Unlock()

	// Pre-approval item has no processId yet; runtime must not include approval wait.
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-approval","type":"commandExecution","command":"sleep 60","status":"inProgress","cwd":"/tmp/ws",
		"startedAtMs":1700000300000
	}}`)
	// Resumed running item carries processId and a startedAtMs 3m before attachment.
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-resumed","type":"commandExecution","command":"just watch","processId":"proc-resumed","status":"inProgress","cwd":"/tmp/ws",
		"startedAtMs":1700000120000
	}}`)
	f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2
	})

	// User waits 30s at the approval prompt before the shell actually launches.
	now = now.Add(30 * time.Second)
	f.server.mu.Lock()
	f.server.bgTerminals = []map[string]any{
		{"threadId": "thr-main", "turnId": "turn-1", "itemId": "cmd-approval", "processId": "proc-approved", "command": "sleep 60", "cwd": "/tmp/ws"},
		{"threadId": "thr-main", "turnId": "turn-1", "itemId": "cmd-resumed", "processId": "proc-resumed", "command": "just watch", "cwd": "/tmp/ws"},
	}
	f.server.mu.Unlock()

	f.send(sessionapi.NativeOperation{Command: new("/ps")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Processes && len(ev.Frame.Details.View.Pages) == 2
	})

	inspectAt := now.Add(2 * time.Second)
	_ = renderDirectNativeText(t, f, ev, inspectAt, 90, 20)
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\r"})
	approvalDetail := renderDirectNativeText(t, f, ev, inspectAt, 90, 20)
	if !strings.Contains(approvalDetail, "Runtime: 2s") {
		t.Fatalf("approval-delayed shell runtime should exclude approval wait (want 2s):\n%s", approvalDetail)
	}

	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[D"})
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[B"})
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\r"})
	resumedDetail := renderDirectNativeText(t, f, ev, inspectAt, 90, 20)
	if !strings.Contains(resumedDetail, "Runtime: 3m32s") {
		t.Fatalf("resumed shell runtime should preserve startedAtMs (want 3m32s):\n%s", resumedDetail)
	}
}
