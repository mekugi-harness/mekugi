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
		"id":"cmd-compound","type":"commandExecution","command":"`+compoundCmd+`","status":"inProgress","cwd":"/tmp/ws",
		"display":{
			"script":"`+compoundCmd+`",
			"segments":["cd .worktrees/issue119","just test-native -- -p codex-app-server"],
			"stepKinds":["run","run"]
		}
	}}`)
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1","item":{
		"id":"cmd-search","type":"commandExecution","command":"`+searchCmd+`","status":"inProgress","cwd":"/tmp/ws",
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
		"Command: " + compoundCmd,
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
		"id":"cmd-search","type":"commandExecution","command":"`+searchCmd+`","status":"completed","exitCode":0,"durationMs":15000,"cwd":"/tmp/ws",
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
	}
	f.server.mu.Unlock()

	f.send(sessionapi.NativeOperation{Command: new("/ps")})
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Processes && len(ev.Frame.Details.View.Pages) == 1
	})
	// Single active process opens straight into detail view.
	detail := renderDirectNativeText(t, f, ev, start.Add(7*time.Second), 90, 20)
	for _, want := range []string{
		"Status: running",
		"Runtime: 7s",
		"Command: tail -f server.log",
	} {
		if !strings.Contains(detail, want) {
			t.Fatalf("untracked detail view missing %q:\n%s", want, detail)
		}
	}
}
