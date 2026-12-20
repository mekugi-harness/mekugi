package launch

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/charmbracelet/x/vt"
	"github.com/creack/pty/v2"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
)

func TestUISnapshotNativeSessionShortcuts(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	f.client.accept(ev)
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "?"})
	f.assert("session-shortcuts", ev, 132, 32)
}

// Enter the same dispatcher on the initial launch and after syscall.Exec.
func runReloadPTYFixture() {
	path := os.Getenv("MEKUGI_RELOAD_STATE_FILE")
	if path != "" {
		info, err := os.Lstat(path)
		if err != nil || info.Mode() != 0o600 || strings.Contains(strings.Join(append(os.Environ(), os.Args...), "\n"), "parked") {
			fmt.Fprintln(os.Stderr, "unsafe reload handoff")
			os.Exit(2)
		}
		fmt.Fprintf(os.Stdout, "replacement pid %d\n", os.Getpid())
	}
	os.Exit(Run())
}

func TestReloadPTY(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("CODEX_HOME", home)
	socket, err := nativeAppServerSocketPath()
	if err != nil {
		t.Fatal(err)
	}
	server := startMockNativeAppServer(t, socket)
	server.mu.Lock()
	server.overrides["thread/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"thr-main","name":"Reload target"}]}`)
	}
	server.overrides["turn/start"] = func(jsontext.Value) any {
		return jsontext.Value(`{"turn":{"id":"side-turn","status":"completed"}}`)
	}
	server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"thr-main","status":{"type":"idle"}},
			{"id":"thr-first","agentNickname":"first","parentThreadId":"thr-main","status":{"type":"active"}},
			{"id":"thr-child","agentNickname":"second","parentThreadId":"thr-main","status":{"type":"active"}}]}`)
	}
	thread := func(raw jsontext.Value) any {
		var p struct {
			Thread string `json:"threadId"`
		}
		if err := json.Unmarshal(raw, &p); err != nil {
			return mockRPCError(err.Error())
		}
		switch p.Thread {
		case "thr-main":
			return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws","turns":[{"id":"root-turn","status":"completed",
				"items":[{"id":"main-answer","type":"agentMessage","text":"Main transcript"}]}]}}`)
		case "thr-side":
			return jsontext.Value(`{"thread":{"id":"thr-side","threadSource":"mekugi_side","turns":[
				{"id":"root-turn","items":[{"id":"main-answer","type":"agentMessage","text":"Hidden fork history"}]},
				{"id":"side-turn","status":"completed","items":[{"id":"side-answer","type":"agentMessage","text":"One-off transcript"}]}]}}`)
		default:
			return jsontext.Value(fmt.Sprintf(`{"thread":{"id":%q,"turns":[{"id":"child-turn","status":"completed",
				"items":[{"id":"child-answer","type":"agentMessage","text":"%s transcript"}]}]}}`, p.Thread, p.Thread))
		}
	}
	server.overrides["thread/resume"], server.overrides["thread/read"] = thread, thread
	server.mu.Unlock()

	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, os.Args[0], "--ansi-faint=off", "codex", "-p", "fixture", "-C", "/tmp/ws", "resume", "thr-prior")
	cmd.Dir = home
	cmd.Env = []string{"MEKUGI_RELOAD_PTY_TEST=1", "TERM=xterm-256color", "HOME=" + home, "CODEX_HOME=" + home,
		"TMPDIR=" + home, "XDG_CONFIG_HOME=" + home, "XDG_STATE_HOME=" + home}
	output, chunks, send, await := startNativePTY(t, ctx, cancel, cmd)
	reload := func(keys, needle string) string {
		t.Helper()
		output.Reset()
		send(keys)
		marker := fmt.Sprintf("replacement pid %d", cmd.Process.Pid)
		await(marker)
		shown := await(needle)
		if strings.Contains(output.String(), "Unsent draft") {
			t.Fatalf("successful reload printed an unsent draft:\n%s", ansi.Strip(output.String()))
		}
		if paths, err := filepath.Glob(filepath.Join(home, "mekugi-reload-*")); err != nil || len(paths) > 0 {
			t.Fatalf("handoff still present: %v %v", paths, err)
		}
		return shown
	}
	await("thr-prior transcript")
	send("/resume Reload target\r")
	await("Main transcript")
	send("/oneoff review\r")
	await("One-off")
	send("parked side")
	await("parked side")
	send("\x021")
	await("Main transcript")
	send("parked 主!\x1b[D")
	await("parked 主!")
	server.mu.Lock()
	connection := server.conn
	server.mu.Unlock()
	_ = connection.CloseNow()
	await("Reconnecting")
	await("parked 主!")
	send("\x023")
	clickNativeTab(t, send, await("second"), "second")
	await("thr-child transcript")
	reload("\x02r\x02R", "thr-child transcript")
	server.send(t, map[string]any{"jsonrpc": "2.0", "method": "item/completed", "params": jsontext.Value(`{"threadId":"thr-child","turnId":"child-turn","item":{"id":"followup","type":"agentMessage","text":"Live child update"}}`)})
	await("Live child update")
	send("\x021")
	await("parked 主!")
	send("X")
	clickNativeTab(t, send, await("parked 主X!"), "One-off")
	if shown := await("parked side"); strings.Contains(shown, "Hidden fork history") {
		t.Fatalf("One-off exposed Main's history:\n%s", shown)
	}
	send("Y")
	await("parked sideY")
	send("\x021")
	await("parked 主X!")
	send("\x03")
	await("Draft cleared")
	shown := reload("/reload\r", "Main transcript")
	if strings.Contains(shown, "/reload") {
		t.Fatalf("reload command became a draft:\n%s", shown)
	}
	send("parked main")
	clickNativeTab(t, send, await("parked main"), "One-off")
	await("parked sideY")
	send("\x03")
	await("Draft cleared")
	reload("/reload\r", "One-off transcript")
	send("\x021")
	await("parked main")
	send("/suffix")
	await("parked main/suffix")
	// The file must still be consumed and its unsent text returned when
	// the next process fails before entering the raw terminal.
	server.mu.Lock()
	server.overrides["thread/resume"] = func(jsontext.Value) any { return mockRPCError("no saved Main") }
	server.mu.Unlock()
	output.Reset()
	send("\x02R")
	for chunk := range chunks {
		output.Write(chunk)
	}
	if err := cmd.Wait(); err == nil || ctx.Err() != nil {
		t.Fatalf("expected failed Main admission: %v/%v", err, ctx.Err())
	}
	fallback := ansi.Strip(output.String())
	if !strings.Contains(fallback, "no saved Main") || strings.Count(fallback, "Unsent draft:") != 1 || !strings.Contains(fallback, "parked main/suffix") {
		t.Fatalf("lost draft on failed Main admission:\n%s", fallback)
	}
	if files, err := filepath.Glob(filepath.Join(home, "mekugi-reload-*")); err != nil || len(files) > 0 {
		t.Fatalf("failed admission retained handoff: %v %v", files, err)
	}
	server.mu.Lock()
	defer server.mu.Unlock()
	for method, want := range map[string]int{
		"thread/fork": 1, "turn/start": 1, "turn/steer": 0, "turn/interrupt": 0, "thread/queue/add": 0,
		"thread/archive": 0, "thread/inputHistory/append": 1,
	} {
		if got := len(server.params[method]); got != want {
			t.Errorf("%s called %d times, want %d: %s", method, got, want, server.params[method])
		}
	}
	for _, raw := range server.params["thread/resume"] {
		if bytes.Contains(raw, []byte("MEKUGI_RELOAD_STATE_FILE")) || bytes.Contains(raw, []byte("MEKUGI_RELOAD_NOTICE")) {
			t.Fatalf("reload environment leaked into thread/resume")
		}
	}
}

func startNativePTY(t *testing.T, ctx context.Context, cancel context.CancelFunc, cmd *exec.Cmd) (*bytes.Buffer, <-chan []byte, func(string), func(string) string) {
	t.Helper()
	size := &pty.Winsize{Cols: 120, Rows: 30}
	terminal, err := pty.StartWithSize(cmd, size)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { terminal.Close() })
	t.Cleanup(func() {
		cancel()
		if cmd.ProcessState == nil {
			_ = cmd.Wait()
		}
	})
	screen := vt.NewEmulator(int(size.Cols), int(size.Rows))
	stop := startEmulatorReplies(terminal, screen)
	t.Cleanup(stop)
	chunks := readPTYChunks(ctx, terminal, 32768, 16)
	output := new(bytes.Buffer)
	send := func(keys string) {
		t.Helper()
		if _, err := io.WriteString(terminal, keys); err != nil {
			t.Fatal(err)
		}
	}
	await := func(needle string) string {
		t.Helper()
		for {
			select {
			case chunk, ok := <-chunks:
				if !ok {
					t.Fatalf("PTY closed before %q:\n%s", needle, ansi.Strip(output.String()))
				}
				output.Write(chunk)
				if _, err := screen.Write(chunk); err != nil {
					t.Fatal(err)
				}
				shown := screen.String()
				if needle != "Reconnecting" && strings.Contains(shown, "Reconnecting") {
					continue
				}
				if strings.Contains(shown, needle) || (strings.HasPrefix(needle, "replacement pid") || strings.HasPrefix(needle, "7501;")) && strings.Contains(output.String(), needle) {
					return shown
				}
			case <-ctx.Done():
				t.Fatalf("waiting for %q:\n%s\n%s", needle, screen.String(), ansi.Strip(output.String()))
			}
		}
	}

	return output, chunks, send, await
}

func clickNativeTab(t *testing.T, send func(string), shown, label string) {
	t.Helper()
	t.Helper()
	for y, line := range strings.Split(shown, "\n") {
		if left, _, ok := strings.Cut(line, label); ok && (label != "One-off" || strings.Contains(left, "Main")) {
			x := ansi.StringWidth(left) + 2
			send(fmt.Sprintf("\x1b[<0;%d;%dM\x1b[<0;%d;%dm", x, y+1, x, y+1))
			return
		}
	}
	t.Fatalf("missing %q:\n%s", label, shown)
}
