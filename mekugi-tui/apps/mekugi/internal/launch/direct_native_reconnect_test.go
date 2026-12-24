package launch

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestUISnapshotNativeDaemonReconnect(t *testing.T) {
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
	for _, cmd := range []string{"/oneoff inspect", "/btw explain"} {
		f.send(sessionapi.NativeOperation{Command: new(cmd)})
	}
	for !r.active.event.Frame.View.BTWRunning || r.active.event.Frame.View.Input.ID != "thr-side" {
		pump()
	}

	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(p jsontext.Value) any {
		var args struct {
			ThreadID string `json:"threadId"`
		}
		if err := json.Unmarshal(p, &args); err != nil {
			return mockRPCError(err.Error())
		}
		return map[string]any{"thread": map[string]any{"id": args.ThreadID, "cwd": "/tmp/ws"}}
	}
	old := f.server.conn
	f.server.overrides["thread/shellCommand"] = func(jsontext.Value) any {
		_ = old.CloseNow()
		return nil
	}
	f.server.mu.Unlock()
	editor := r.active.editor("side:thr-side")
	editor.Replace(composer.Draft{Text: "!pwd"})
	r.active.composer(terminalsession.ComposerInput{Command: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer, Thread: "thr-side"}})
	r.schedule()
	editor.Insert("local draft")
	for !r.active.reconnecting {
		pump()
	}
	f.assert("daemon-reconnect", r.active.event, 88, 13)
	for r.active == &f.client || r.active.event.Frame.View.Main.ID == "" {
		pump()
	}
	view := r.active.event.Frame.View
	if view.Main.ID != "thr-main" || view.Input.ID != "thr-side" || view.Displayed.ID != "thr-side" || r.active.editor("side:thr-side").Text != "local draft" {
		t.Fatalf("lost selected side or draft: main=%+v input=%+v displayed=%+v draft=%q", view.Main, view.Input, view.Displayed, r.active.editor("side:thr-side").Text)
	}
	f.notify("turn/started", `{"threadId":"thr-side","turn":{"id":"after-restart"}}`)
	for r.active.event.Frame.View.Interrupt.Turn != "after-restart" {
		pump()
	}
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	var ids []string
	for _, p := range f.server.params["thread/resume"] {
		var args struct {
			ThreadID string `json:"threadId"`
		}
		if err := json.Unmarshal(p, &args); err != nil {
			t.Fatal(err)
		}
		ids = append(ids, args.ThreadID)
	}
	if len(r.active.unknown) != 1 || r.active.unknown[0].Text != "!pwd" || len(f.server.params["thread/shellCommand"]) != 1 {
		t.Fatalf("lost or replayed pending shell input: unknown=%v, methods=%v", r.active.unknown, f.server.methods)
	}
	if !slices.Equal(ids, []string{"thr-main", "thr-side", "thr-btw"}) || len(f.server.params["thread/start"]) != 1 || len(f.server.params["thread/fork"]) != 2 || len(f.server.params["turn/start"]) != 2 {
		t.Fatalf("unexpected recovery requests: resume=%v methods=%v", ids, f.server.methods)
	}
}

func TestNativeReconnectStartsAbsentDaemon(t *testing.T) {
	f := newNativeParitySnapshot(t)
	// Observe the launcher at the real process boundary. Holding readiness also
	// exercises cancellation of a reconnect while replacement startup is pending.
	notify := filepath.Join(shortTempDir(t), "started")
	listener, err := net.ListenUnix("unix", &net.UnixAddr{Net: "unix", Name: notify})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	// The launched fixture signals readiness to the test, not the socket
	// client, so the reconnect stays pending until canceled.
	t.Setenv("TEST_RECONNECT_NOTIFY", notify)
	t.Setenv("PATH", installNativeAppServerFixtureWrapper(t))
	if err := os.Remove(f.socket); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(f.ctx)
	defer cancel()
	done := make(chan error, 1)
	go func() { _, err := f.conn.Reconnect(ctx); done <- err }()
	deadline, _ := f.ctx.Deadline()
	_ = listener.SetDeadline(deadline)
	conn, err := listener.Accept()
	if err != nil {
		t.Fatal(err)
	}
	_ = conn.Close()
	cancel()
	if err := <-done; err == nil {
		t.Fatal("canceled startup unexpectedly attached")
	}
}

func TestNativeReconnectBoundsRepeatedLoss(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		f.server.mu.Lock()
		conn := f.server.conn
		f.server.mu.Unlock()
		_ = conn.CloseNow()
		return nil
	}
	f.server.mu.Unlock()
	if _, err := f.conn.Reconnect(f.ctx); err == nil || f.ctx.Err() != nil {
		t.Fatalf("expected bounded reconnect failure, got %v (caller: %v)", err, f.ctx.Err())
	}
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	if attempts := len(f.server.params["thread/resume"]); attempts != 4 {
		t.Fatalf("got %d reconnect attempts", attempts)
	}
}

func TestNativeReconnectRespectsServerCommand(t *testing.T) {
	h := newLifecycleHarness(t, false)
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	if _, err := ensureNativeServer(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	transport := controlapi.ControlTransport(h.socket)
	defer transport.CloseIdleConnections()
	for _, command := range []string{"restart", "stop"} {
		conn, _, err := websocket.Dial(ctx, "ws://mekugi/", &websocket.DialOptions{HTTPClient: &http.Client{Transport: transport}})
		if err != nil {
			t.Fatal(err)
		}
		recovered := make(chan error, 1)
		go func() {
			defer conn.CloseNow()
			_, _, err := conn.Read(ctx)
			if !controlapi.NativeServerDisconnected(err) {
				recovered <- fmt.Errorf("expected native disconnect: %w", err)
				return
			}
			recovered <- ensureNativeServerForReconnect(ctx, h.socket)
		}()
		var out, stderr bytes.Buffer
		if code := RunServer(ctx, []string{command, "--socket", h.socket}, &out, &stderr); code != 0 {
			t.Fatalf("%s: %s", command, stderr.String())
		}
		err = <-recovered
		_, state, probeErr := queryDaemonStatus(ctx, h.socket)
		if probeErr != nil {
			t.Fatal(probeErr)
		}
		if command == "restart" && (err != nil || state != daemonRunning) {
			t.Fatalf("restart: recovery=%v state=%v", err, state)
		}
		if command == "stop" && (err == nil || state != daemonStopped) {
			t.Fatalf("stop: recovery=%v state=%v", err, state)
		}
	}
	if _, err := ensureNativeServer(ctx, h.socket); err != nil {
		t.Fatalf("explicit launch after stop: %v", err)
	}
	if got := len(h.readReceipts()); got != 3 {
		t.Fatalf("expected launch, restart and user relaunch, got %d daemon starts", got)
	}
}
