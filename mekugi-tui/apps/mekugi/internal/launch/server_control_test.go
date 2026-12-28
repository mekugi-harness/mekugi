package launch

import (
	"bytes"
	"context"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httputil"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/commandargs"
)

type lifecycleFixtureConfig struct {
	RelaySocket        string `json:"relaySocket,omitzero"`
	ReceiptsPath       string `json:"receiptsPath"`
	WrapperPath        string `json:"wrapperPath"`
	CodeModeHostPath   string `json:"codeModeHostPath,omitzero"`
	Legacy404          bool   `json:"legacy404,omitzero"`
	ForceExternal      bool   `json:"forceExternal,omitzero"`
	InitialTurns       int    `json:"initialTurns,omitzero"`
	DrainReleaseFile   string `json:"drainReleaseFile,omitzero"`
	ConnectBeforeDrain bool   `json:"connectBeforeDrain,omitzero"`
	IgnoreSIGTERM      bool   `json:"ignoreSigterm,omitzero"`
	ChildPIDFile       string `json:"childPidFile,omitzero"`
	// BusyStatusProbes ends InitialTurns after that many status probes.
	BusyStatusProbes int `json:"busyStatusProbes,omitzero"`
}

type lifecycleFixtureReceipt struct {
	PID           int      `json:"pid"`
	Args          []string `json:"args"`
	ManagedDaemon bool     `json:"managedDaemon"`
	SIGTERMS      int      `json:"sigterms,omitzero"`
}

func fixtureProtectedSocketPath(listenSocket string) string {
	return filepath.Join(filepath.Dir(listenSocket), "protected-daemon.sock")
}

func runLifecycleServerFixture() {
	for i, arg := range os.Args {
		if arg == "--protected-socket-path" && i+1 < len(os.Args) {
			_, _ = fmt.Fprintln(os.Stdout, fixtureProtectedSocketPath(os.Args[i+1]))
			os.Exit(0)
		}
	}
	cfgPath := os.Getenv("MEKUGI_LIFECYCLE_SERVER_FIXTURE")
	raw, err := os.ReadFile(cfgPath)
	if err != nil {
		os.Exit(81)
	}
	var cfg lifecycleFixtureConfig
	if err := json.Unmarshal(raw, &cfg); err != nil {
		os.Exit(82)
	}
	var listenSocket string
	managed := slices.Contains(os.Args[1:], "--managed-daemon")
	for i, arg := range os.Args {
		if arg == "--listen" && i+1 < len(os.Args) {
			listenSocket = strings.TrimPrefix(os.Args[i+1], "unix://")
		}
	}
	if listenSocket == "" {
		os.Exit(83)
	}
	if cfg.ForceExternal {
		managed = false
	}

	var serverID *daemonExecutableIdentity
	if cfg.WrapperPath != "" {
		serverID, _ = captureExecutableIdentity(cfg.WrapperPath)
	}
	var hostID *daemonExecutableIdentity
	if cfg.CodeModeHostPath != "" {
		hostID, _ = captureExecutableIdentity(cfg.CodeModeHostPath)
	}

	// Optional stdin-EOF child simulating codex-code-mode-host over grpc-stdio.
	var childStdin io.WriteCloser
	if cfg.ChildPIDFile != "" {
		child := exec.Command("/bin/sh", "-c", "cat >/dev/null")
		pipe, pipeErr := child.StdinPipe()
		if pipeErr == nil && child.Start() == nil {
			childStdin = pipe
			_ = os.WriteFile(cfg.ChildPIDFile, []byte(strconv.Itoa(child.Process.Pid)), 0o600)
			go func() { _ = child.Wait() }()
		}
	}
	defer func() {
		if childStdin != nil {
			_ = childStdin.Close()
		}
	}()

	appendReceipt := func(r lifecycleFixtureReceipt) {
		data, mErr := json.Marshal(&r)
		if mErr != nil {
			return
		}
		f, fErr := os.OpenFile(cfg.ReceiptsPath, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
		if fErr != nil {
			return
		}
		_, _ = f.Write(append(data, '\n'))
		_ = f.Close()
	}
	appendReceipt(lifecycleFixtureReceipt{
		PID:           os.Getpid(),
		Args:          slices.Clone(os.Args[1:]),
		ManagedDaemon: managed,
	})

	bindPath := listenSocket
	if !managed && cfg.RelaySocket == "" {
		if err := os.MkdirAll(filepath.Dir(listenSocket), 0o700); err != nil {
			os.Exit(84)
		}
		bindPath = fixtureProtectedSocketPath(listenSocket)
		if os.Symlink(bindPath, listenSocket) != nil {
			os.Exit(84)
		}
	}
	listener, err := listenPrivateUnix(bindPath)
	if err != nil {
		os.Exit(84)
	}

	if cfg.RelaySocket != "" {
		proxy := &httputil.ReverseProxy{
			Rewrite:   func(r *httputil.ProxyRequest) { r.Out.URL.Scheme, r.Out.URL.Host = "http", "mekugi" },
			Transport: controlapi.ControlTransport(cfg.RelaySocket),
		}
		_ = http.Serve(listener, proxy)
		os.Exit(0)
	}

	var draining atomic.Bool
	var conns atomic.Int64
	var turns atomic.Int64
	var statusProbes atomic.Int64
	turns.Store(int64(cfg.InitialTurns))

	srv := &http.Server{}
	srv.Handler = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/daemon/drain-if-idle/"+strconv.Itoa(os.Getpid()) && r.Method == http.MethodPost {
			if cfg.ConnectBeforeDrain {
				conns.Store(1)
			}
			if !managed || conns.Load() != 0 || turns.Load() != 0 {
				w.WriteHeader(http.StatusConflict)
				return
			}
			w.WriteHeader(http.StatusNoContent)
			if err := http.NewResponseController(w).Flush(); err == nil {
				go srv.Close()
			}
			return
		}
		if r.URL.Path == daemonStatusPath {
			if cfg.Legacy404 {
				http.NotFound(w, r)
				return
			}
			if cfg.BusyStatusProbes > 0 && statusProbes.Add(1) > int64(cfg.BusyStatusProbes) {
				turns.Store(0)
			}
			snap := daemonStatusResponse{
				Revision:               "abc1234-dirty",
				PID:                    os.Getpid(),
				ManagedDaemon:          managed,
				Draining:               draining.Load(),
				Connections:            int(conns.Load()),
				RunningTurns:           int(turns.Load()),
				ServerExecutable:       serverID,
				CodeModeHostExecutable: hostID,
			}
			body, _ := json.Marshal(&snap)
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusOK)
			_, _ = w.Write(body)
			return
		}
		conn, acceptErr := websocket.Accept(w, r, nil)
		if acceptErr != nil {
			return
		}
		defer conn.CloseNow()
		_, _, _ = conn.Read(r.Context())
	})

	sigCh := make(chan os.Signal, 4)
	signal.Notify(sigCh, syscall.SIGHUP, syscall.SIGTERM, os.Interrupt)
	defer signal.Stop(sigCh)

	go func() {
		sigCount := 0
		for sig := range sigCh {
			sigCount++
			if cfg.IgnoreSIGTERM {
				continue
			}
			draining.Store(true)
			if sigCount >= 2 && sig != syscall.SIGHUP {
				_ = srv.Close()
				_ = listener.Close()
				_ = os.Remove(listenSocket)
				os.Exit(0)
			}
			if cfg.DrainReleaseFile != "" {
				go func() {
					for {
						if _, statErr := os.Stat(cfg.DrainReleaseFile); statErr == nil {
							turns.Store(0)
							_ = srv.Close()
							_ = listener.Close()
							_ = os.Remove(listenSocket)
							os.Exit(0)
						}
						time.Sleep(15 * time.Millisecond)
					}
				}()
				continue
			}
			_ = srv.Close()
			_ = listener.Close()
			_ = os.Remove(listenSocket)
			os.Exit(0)
		}
	}()

	_ = srv.Serve(listener)
	_ = listener.Close()
	_ = os.Remove(listenSocket)
	os.Exit(0)
}

type lifecycleHarness struct {
	t        *testing.T
	dir      string
	binDir   string
	socket   string
	cfgPath  string
	receipts string
	wrapper  string
	hostBin  string
}

func newLifecycleHarness(t *testing.T, withSiblingHost bool) *lifecycleHarness {
	t.Helper()
	// The rendezvous socket lives in dir; keep it within the sun_path limit.
	dir := shortTempDir(t)
	binDir := filepath.Join(dir, "bin")
	if err := os.MkdirAll(binDir, 0o700); err != nil {
		t.Fatal(err)
	}
	h := &lifecycleHarness{
		t:        t,
		dir:      dir,
		binDir:   binDir,
		socket:   filepath.Join(dir, "ctrl", "app-server-control.sock"),
		cfgPath:  filepath.Join(dir, "fixture-cfg.json"),
		receipts: filepath.Join(dir, "receipts.jsonl"),
		wrapper:  filepath.Join(binDir, "mekugi-app-server"),
	}
	h.writeBinary(h.wrapper, "#!/bin/sh\n# v1\nexec "+commandargs.Quote(os.Args[0])+" \"$@\"\n")
	if withSiblingHost {
		h.hostBin = filepath.Join(binDir, codeModeHostBinaryName)
		h.writeBinary(h.hostBin, "#!/bin/sh\n# host-v1\nexit 0\n")
	}
	h.writeConfig(lifecycleFixtureConfig{})
	t.Setenv("PATH", binDir+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("MEKUGI_LIFECYCLE_SERVER_FIXTURE", h.cfgPath)
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		var out, errOut bytes.Buffer
		_ = RunServer(ctx, []string{"stop", "--socket", h.socket, "--force", "--timeout", "2s"}, &out, &errOut)
		for _, r := range h.readReceipts() {
			if p, findErr := os.FindProcess(r.PID); findErr == nil {
				_ = p.Signal(syscall.SIGKILL)
			}
		}
	})
	return h
}

func (h *lifecycleHarness) writeBinary(path, body string) {
	h.t.Helper()
	tmp, err := os.CreateTemp(filepath.Dir(path), ".bin-*")
	if err != nil {
		h.t.Fatal(err)
	}
	tmpPath := tmp.Name()
	if _, err := tmp.WriteString(body); err != nil {
		_ = tmp.Close()
		h.t.Fatal(err)
	}
	if err := tmp.Chmod(0o700); err != nil {
		_ = tmp.Close()
		h.t.Fatal(err)
	}
	if err := tmp.Close(); err != nil {
		h.t.Fatal(err)
	}
	if err := os.Rename(tmpPath, path); err != nil {
		h.t.Fatal(err)
	}
}

func (h *lifecycleHarness) writeConfig(cfg lifecycleFixtureConfig) {
	h.t.Helper()
	cfg.ReceiptsPath = h.receipts
	cfg.WrapperPath = h.wrapper
	cfg.CodeModeHostPath = h.hostBin
	data, err := json.Marshal(&cfg)
	if err != nil {
		h.t.Fatal(err)
	}
	if err := os.WriteFile(h.cfgPath, data, 0o600); err != nil {
		h.t.Fatal(err)
	}
}

func (h *lifecycleHarness) readReceipts() []lifecycleFixtureReceipt {
	h.t.Helper()
	data, err := os.ReadFile(h.receipts)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		h.t.Fatal(err)
	}
	var out []lifecycleFixtureReceipt
	for line := range bytes.Lines(data) {
		line = bytes.TrimSpace(line)
		if len(line) == 0 {
			continue
		}
		var item lifecycleFixtureReceipt
		if err := json.Unmarshal(line, &item); err != nil {
			h.t.Fatal(err)
		}
		out = append(out, item)
	}
	return out
}

func TestManagedDaemonStartupWritesPrivatePIDAndAutoRestartsWhenStaleAndIdle(t *testing.T) {
	h := newLifecycleHarness(t, true)
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	notice, err := ensureNativeServerWithNotice(ctx, h.socket)
	if err != nil {
		t.Fatal(err)
	}
	if notice != "" {
		t.Fatalf("unexpected stale notice on fresh launch: %q", notice)
	}

	receipts := h.readReceipts()
	if len(receipts) != 1 || !receipts[0].ManagedDaemon {
		t.Fatalf("expected single managed launch, got %+v", receipts)
	}
	firstPID := receipts[0].PID

	// Verify 0600 PID file with process and binary identities.
	pidInfo, err := os.Lstat(daemonPIDPath(h.socket))
	if err != nil {
		t.Fatal(err)
	}
	if pidInfo.Mode().Perm() != 0o600 {
		t.Fatalf("PID file permissions = %o, want 0600", pidInfo.Mode().Perm())
	}
	rec, err := readDaemonPIDRecord(h.socket)
	if err != nil || rec == nil || rec.PID != firstPID || rec.ServerExecutable == nil || rec.CodeModeHostExecutable == nil {
		t.Fatalf("unexpected PID record: rec=%+v err=%v", rec, err)
	}

	// Status reports running (fresh).
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"status", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("status exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "running (fresh)") {
		t.Fatalf("expected running (fresh), got:\n%s", out.String())
	}

	// Atomically replace sibling codex-code-mode-host -> status reports stale.
	h.writeBinary(h.hostBin, "#!/bin/sh\n# host-v2-updated\nexit 0\n")
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"status", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("stale status exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "running (stale: codex-code-mode-host)") {
		t.Fatalf("expected stale host status, got:\n%s", out.String())
	}

	// Concurrent ensureNativeServerWithNotice callers serialize and restart ONCE.
	var wg sync.WaitGroup
	errs := make(chan error, 4)
	notices := make(chan string, 4)
	for range 4 {
		wg.Go(func() {
			n, callErr := ensureNativeServerWithNotice(ctx, h.socket)
			notices <- n
			errs <- callErr
		})
	}
	wg.Wait()
	close(errs)
	close(notices)
	for callErr := range errs {
		if callErr != nil {
			t.Fatal(callErr)
		}
	}
	for n := range notices {
		if n != "" {
			t.Fatalf("expected idle auto-restart with empty notice, got %q", n)
		}
	}

	receipts = h.readReceipts()
	if len(receipts) != 2 || receipts[1].PID == firstPID {
		t.Fatalf("expected single replacement restart, got %+v", receipts)
	}
}

func TestServerRestartIfIdleClearsExplicitStopMarker(t *testing.T) {
	h := newLifecycleHarness(t, true)
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	firstPID := h.readReceipts()[0].PID

	// Make the managed daemon stale while idle and plant a leftover 1-byte
	// explicit-stop marker (as left by a timed-out stop).
	h.writeBinary(h.hostBin, "#!/bin/sh\n# host-v2-updated\nexit 0\n")
	lockPath := h.socket + ".startup.lock"
	if err := os.WriteFile(lockPath, []byte{0}, 0o600); err != nil {
		t.Fatal(err)
	}

	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"restart", "--if-idle", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("restart --if-idle exit=%d stderr=%s", code, errOut.String())
	}
	receipts := h.readReceipts()
	if len(receipts) != 2 || receipts[1].PID == firstPID {
		t.Fatalf("expected replacement daemon after restart --if-idle, got %+v", receipts)
	}
	secondPID := receipts[1].PID

	info, err := os.Stat(lockPath)
	if err != nil {
		t.Fatal(err)
	}
	if info.Size() != 0 {
		t.Fatalf("startup lock size after restart --if-idle = %d, want 0", info.Size())
	}

	// Simulate the newly started daemon crashing; reconnect must auto-relaunch
	// rather than treating the crash as an explicit stop.
	if err := syscall.Kill(secondPID, syscall.SIGKILL); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if err := syscall.Kill(secondPID, 0); errors.Is(err, syscall.ESRCH) {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	if err := ensureNativeServerForReconnect(ctx, h.socket); err != nil {
		t.Fatalf("reconnect after crash failed: %v", err)
	}
	receipts = h.readReceipts()
	if len(receipts) != 3 || receipts[2].PID == secondPID {
		t.Fatalf("expected reconnect to relaunch crashed daemon, got %+v", receipts)
	}

	// Stopping explicitly must keep the stop marker intact when restart --if-idle is a no-op.
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("stop exit=%d stderr=%s", code, errOut.String())
	}
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"restart", "--if-idle", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("noop restart --if-idle exit=%d stderr=%s", code, errOut.String())
	}
	if err := ensureNativeServerForReconnect(ctx, h.socket); err == nil || !strings.Contains(err.Error(), "explicitly stopped") {
		t.Fatalf("expected explicitly stopped error after noop restart --if-idle, got %v", err)
	}
}

func TestRunningDaemonWithMissingInstallation(t *testing.T) {
	h := newLifecycleHarness(t, true)
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", h.dir)
	if notice, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil || notice != "" {
		t.Fatalf("unchanged daemon outside PATH: notice=%q err=%v", notice, err)
	}
	if err := os.Remove(h.wrapper); err != nil {
		t.Fatal(err)
	}
	if notice, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil || !strings.Contains(notice, "missing on disk") {
		t.Fatalf("missing server: notice=%q err=%v", notice, err)
	}
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"status", "--socket", h.socket}, &out, &errOut); code != 0 || !strings.Contains(out.String(), "missing on disk") {
		t.Fatalf("status: exit=%d stdout=%q stderr=%q", code, out.String(), errOut.String())
	}
	if !strings.Contains(out.String(), "revision: abc1234-dirty\n") {
		t.Fatalf("status lost running revision with binary removed: %s", out.String())
	}
	if code := RunServer(ctx, []string{"restart", "--if-idle", "--socket", h.socket}, &out, &errOut); code != 0 || !strings.Contains(errOut.String(), "missing on disk") {
		t.Fatalf("conditional restart: exit=%d stderr=%q", code, errOut.String())
	}
	if code := RunServer(ctx, []string{"restart", "--socket", h.socket}, &out, &errOut); code == 0 || !strings.Contains(errOut.String(), "cannot locate replacement") {
		t.Fatalf("explicit restart: exit=%d stderr=%q", code, errOut.String())
	}
	if _, state, err := queryDaemonStatus(ctx, h.socket); err != nil || state != daemonRunning || len(h.readReceipts()) != 1 {
		t.Fatalf("original daemon no longer running: state=%v err=%v", state, err)
	}
}

func TestStaleBusyAndExternalDaemonsStayRunningWithNotice(t *testing.T) {
	h := newLifecycleHarness(t, false)
	// The snapshot is idle, but a connection wins admission before the conditional drain.
	h.writeConfig(lifecycleFixtureConfig{ConnectBeforeDrain: true})
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	firstPID := h.readReceipts()[0].PID

	// Replace server binary while busy.
	h.writeBinary(h.wrapper, "#!/bin/sh\n# v2-updated-server\nexec "+commandargs.Quote(os.Args[0])+" \"$@\"\n")

	notice, err := ensureNativeServerWithNotice(ctx, h.socket)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(notice, "mekugi-app-server") || !strings.Contains(notice, "mekugi server restart") {
		t.Fatalf("expected stale busy notice, got %q", notice)
	}
	if got := len(h.readReceipts()); got != 1 {
		t.Fatalf("busy daemon was restarted unexpectedly: %d receipts", got)
	}

	// restart --if-idle must also leave busy daemon running and exit 0 with stderr reminder.
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"restart", "--socket", h.socket, "--if-idle"}, &out, &errOut); code != 0 {
		t.Fatalf("restart --if-idle exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(errOut.String(), "mekugi server restart") {
		t.Fatalf("expected busy reminder on stderr, got %q", errOut.String())
	}
	if got := h.readReceipts(); len(got) != 1 || got[0].PID != firstPID {
		t.Fatalf("busy daemon changed under --if-idle: %+v", got)
	}

	// External (managedDaemon: false) daemon when idle must also not be auto-killed.
	var stopOut, stopErr bytes.Buffer
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket}, &stopOut, &stopErr); code != 0 {
		t.Fatalf("stop exit=%d stderr=%s", code, stopErr.String())
	}
	h.writeConfig(lifecycleFixtureConfig{ForceExternal: true})
	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	h.writeBinary(h.wrapper, "#!/bin/sh\n# v3-external\nexec "+commandargs.Quote(os.Args[0])+" \"$@\"\n")

	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"restart", "--socket", h.socket, "--if-idle"}, &out, &errOut); code != 0 {
		t.Fatalf("external --if-idle exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(errOut.String(), "external daemon") {
		t.Fatalf("expected external daemon reminder, got %q", errOut.String())
	}
	if len(h.readReceipts()) != 2 {
		t.Fatalf("external daemon was auto-restarted: %+v", h.readReceipts())
	}
}

func TestServerStopDrainTimeoutForceAndChildCleanup(t *testing.T) {
	h := newLifecycleHarness(t, false)
	releaseFile := filepath.Join(h.dir, "release-drain")
	childPIDFile := filepath.Join(h.dir, "child.pid")
	h.writeConfig(lifecycleFixtureConfig{
		Legacy404:        true,
		InitialTurns:     1,
		DrainReleaseFile: releaseFile,
		ChildPIDFile:     childPIDFile,
	})
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	firstPID := h.readReceipts()[0].PID

	// Stop without --force times out when turn does not finish, leaving daemon and PID file intact.
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket, "--timeout", "150ms"}, &out, &errOut); code == 0 {
		t.Fatalf("expected non-zero timeout stop, got exit 0 stdout=%s", out.String())
	}
	if !strings.Contains(errOut.String(), "--force") {
		t.Fatalf("expected --force hint on timeout, got %q", errOut.String())
	}
	if _, statErr := os.Stat(daemonPIDPath(h.socket)); statErr != nil {
		t.Fatalf("PID file should remain when stop times out: %v", statErr)
	}
	// A retry cannot use status to tell this pre-status daemon is draining.
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket, "--timeout", "150ms"}, &out, &errOut); code == 0 {
		t.Fatal("retry forced a legacy daemon to exit while its turn was active")
	}
	// Release the active turn -> graceful drain succeeds cleanly.
	if err := os.WriteFile(releaseFile, []byte("done"), 0o600); err != nil {
		t.Fatal(err)
	}
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket, "--timeout", "5s"}, &out, &errOut); code != 0 {
		t.Fatalf("graceful stop after release failed exit=%d stderr=%s", code, errOut.String())
	}
	if _, statErr := os.Stat(daemonPIDPath(h.socket)); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("PID file should be removed after exit, err=%v", statErr)
	}

	// Verify stdin-EOF child (simulating codex-code-mode-host) exited too.
	childPIDBytes, err := os.ReadFile(childPIDFile)
	if err != nil {
		t.Fatal(err)
	}
	childPID, err := strconv.Atoi(strings.TrimSpace(string(childPIDBytes)))
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		_, alive, _ := readProcessIdentity(childPID)
		if !alive {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	if _, alive, _ := readProcessIdentity(childPID); alive {
		t.Fatalf("child process %d survived daemon stop (parent %d)", childPID, firstPID)
	}

	// Stop when already stopped is idempotent (exit 0).
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("already-stopped exit=%d stderr=%s", code, errOut.String())
	}

	// Wedged daemon ignoring SIGTERM is stopped by --force (SIGKILL fallback), and its stdin-EOF child exits.
	childPIDFile2 := filepath.Join(h.dir, "child2.pid")
	h.writeConfig(lifecycleFixtureConfig{
		IgnoreSIGTERM: true,
		ChildPIDFile:  childPIDFile2,
	})
	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"stop", "--socket", h.socket, "--force", "--timeout", "300ms"}, &out, &errOut); code != 0 {
		t.Fatalf("force stop on wedged daemon exit=%d stderr=%s", code, errOut.String())
	}
	childPIDBytes2, err := os.ReadFile(childPIDFile2)
	if err != nil {
		t.Fatal(err)
	}
	childPID2, _ := strconv.Atoi(strings.TrimSpace(string(childPIDBytes2)))
	deadline = time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		_, alive, _ := readProcessIdentity(childPID2)
		if !alive {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	if _, alive, _ := readProcessIdentity(childPID2); alive {
		t.Fatalf("child process %d survived forced daemon stop", childPID2)
	}
}

func TestServerLegacy404AndSocketIsolationAndPIDReuseSafety(t *testing.T) {
	h := newLifecycleHarness(t, false)
	h.writeConfig(lifecycleFixtureConfig{Legacy404: true})
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	// Start a legacy daemon directly (no .pid file).
	cmd := exec.Command(h.wrapper, "--listen", "unix://"+h.socket)
	cmd.Env = serverEnvironment(os.Environ())
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	go func() { _ = cmd.Wait() }()
	for {
		ready, err := probeNativeAppServer(ctx, h.socket)
		if err != nil {
			t.Fatal(err)
		}
		if ready {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}

	t.Chdir(h.dir)
	relativeSocket := filepath.Join("ctrl", filepath.Base(h.socket))
	// Status reports legacy with peer PID.
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"status", "--socket", relativeSocket}, &out, &errOut); code != 0 {
		t.Fatalf("legacy status exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "legacy") || !strings.Contains(out.String(), strconv.Itoa(cmd.Process.Pid)) {
		t.Fatalf("unexpected legacy status output:\n%s", out.String())
	}

	// ensureNativeServerWithNotice and restart --if-idle do NOT kill the legacy daemon.
	notice, err := ensureNativeServerWithNotice(ctx, h.socket)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(notice, "older version") {
		t.Fatalf("expected legacy notice, got %q", notice)
	}
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"restart", "--socket", relativeSocket, "--if-idle"}, &out, &errOut); code != 0 {
		t.Fatalf("legacy --if-idle exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(errOut.String(), "older version") {
		t.Fatalf("expected legacy reminder on stderr, got %q", errOut.String())
	}

	// Explicit restart cleanly replaces the legacy daemon with a managed one.
	h.writeConfig(lifecycleFixtureConfig{Legacy404: false})
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"restart", "--socket", relativeSocket}, &out, &errOut); code != 0 {
		t.Fatalf("explicit legacy restart exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "Restarted mekugi-app-server") {
		t.Fatalf("unexpected restart output: %s", out.String())
	}

	// Reused-PID safety: a stale .pid file with mismatched ProcessIdentity pointing
	// at a live unrelated process (our own test process!) must NEVER be signaled.
	isolatedSocket := filepath.Join(h.dir, "other", "isolated.sock")
	if err := writeDaemonPIDRecord(isolatedSocket, daemonPIDRecord{
		PID: os.Getpid(),
		ProcessIdentity: &daemonProcessIdentity{
			BootID:     "different-boot-id",
			StartTicks: 1,
			StartSec:   1,
			StartUsec:  1,
		},
	}); err != nil {
		t.Fatal(err)
	}
	out.Reset()
	errOut.Reset()
	if code := RunServer(ctx, []string{"stop", "--socket", isolatedSocket, "--force"}, &out, &errOut); code != 0 {
		t.Fatalf("stop on mismatched PID exit=%d stderr=%s", code, errOut.String())
	}
	// Original socket's daemon is still running untouched.
	_, state, err := queryDaemonStatus(ctx, h.socket)
	if err != nil || state != daemonRunning {
		t.Fatalf("stopping isolated socket affected primary daemon: state=%v err=%v", state, err)
	}

	// The same relative path resolves the replacement for stop as well.
	if code := RunServer(ctx, []string{"stop", "--socket", relativeSocket}, &out, &errOut); code != 0 {
		t.Fatalf("relative stop exit=%d stderr=%s", code, errOut.String())
	}
}

func TestServerRestartSerializesWithEnsureAndRecoversCorruptPID(t *testing.T) {
	h := newLifecycleHarness(t, false)
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()

	// Corrupt PID file on stopped socket: status reports stopped (exit 0),
	// and ensureNativeServerWithNotice recovers cleanly.
	if err := os.MkdirAll(filepath.Dir(h.socket), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(daemonPIDPath(h.socket), []byte("{corrupt"), 0o600); err != nil {
		t.Fatal(err)
	}
	var out, errOut bytes.Buffer
	if code := RunServer(ctx, []string{"status", "--socket", h.socket}, &out, &errOut); code != 0 {
		t.Fatalf("status with corrupt pid exit=%d stderr=%s", code, errOut.String())
	}
	if !strings.Contains(out.String(), "status: stopped") {
		t.Fatalf("expected stopped status, got:\n%s", out.String())
	}

	releaseFile := filepath.Join(h.dir, "restart-release")
	h.writeConfig(lifecycleFixtureConfig{
		InitialTurns:     1,
		DrainReleaseFile: releaseFile,
	})
	if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
		t.Fatal(err)
	}
	firstPID := h.readReceipts()[0].PID

	// Next spawn should start without holding turns.
	restartDone := make(chan int, 1)
	var restartOut, restartErr bytes.Buffer
	go func() {
		restartDone <- RunServer(ctx, []string{"restart", "--socket", h.socket, "--timeout", "5s"}, &restartOut, &restartErr)
	}()

	// Wait until the running daemon enters draining state, then launch concurrent
	// ensureNativeServerWithNotice callers that must wait for the replacement.
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		st, state, _ := queryDaemonStatus(ctx, h.socket)
		if state == daemonRunning && st.Draining {
			break
		}
		time.Sleep(15 * time.Millisecond)
	}
	h.writeConfig(lifecycleFixtureConfig{})

	ensureDone := make(chan error, 2)
	for range 2 {
		go func() {
			_, callErr := ensureNativeServerWithNotice(ctx, h.socket)
			ensureDone <- callErr
		}()
	}

	// Release the draining daemon so restart completes.
	if err := os.WriteFile(releaseFile, []byte("go"), 0o600); err != nil {
		t.Fatal(err)
	}
	if code := <-restartDone; code != 0 {
		t.Fatalf("restart exit=%d stdout=%s stderr=%s", code, restartOut.String(), restartErr.String())
	}
	for range 2 {
		if callErr := <-ensureDone; callErr != nil {
			t.Fatal(callErr)
		}
	}

	receipts := h.readReceipts()
	if len(receipts) != 2 || receipts[1].PID == firstPID {
		t.Fatalf("expected exactly one replacement daemon after serialized restart, got %+v", receipts)
	}
	st, state, err := queryDaemonStatus(ctx, h.socket)
	if err != nil || state != daemonRunning || st.PID != receipts[1].PID || st.Draining {
		t.Fatalf("unexpected post-restart status: state=%v status=%+v err=%v", state, st, err)
	}
}

func TestServerManagementRejectsForwardedSocket(t *testing.T) {
	for _, legacy := range []bool{false, true} {
		t.Run(fmt.Sprintf("legacy=%t", legacy), func(t *testing.T) {
			h := newLifecycleHarness(t, false)
			h.writeConfig(lifecycleFixtureConfig{Legacy404: legacy})
			ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
			defer cancel()
			if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
				t.Fatal(err)
			}
			h.writeConfig(lifecycleFixtureConfig{RelaySocket: h.socket})
			forward := filepath.Join(h.dir, "forward.sock")
			relay := exec.CommandContext(ctx, h.wrapper, "--listen", "unix://"+forward)
			if err := relay.Start(); err != nil {
				t.Fatal(err)
			}
			defer func() { _ = relay.Process.Kill(); _ = relay.Wait() }()
			for {
				if ready, err := probeNativeAppServer(ctx, forward); err != nil {
					t.Fatal(err)
				} else if ready {
					break
				}
				if err := waitNativeAppServer(ctx); err != nil {
					t.Fatal(err)
				}
			}
			for _, action := range []string{"stop", "restart"} {
				var errOut bytes.Buffer
				if code := RunServer(ctx, []string{action, "--socket", forward}, io.Discard, &errOut); code != 1 || !strings.Contains(errOut.String(), "cannot verify local app-server") {
					t.Fatalf("%s exit=%d stderr=%s", action, code, &errOut)
				}
				if ready, err := probeNativeAppServer(ctx, forward); err != nil || !ready {
					t.Fatalf("%s disrupted the relay or daemon: ready=%v err=%v", action, ready, err)
				}
			}
		})
	}
}

func TestServerManagementRejectsAmbiguousSocketParent(t *testing.T) {
	h := newLifecycleHarness(t, false)
	base := filepath.Dir(h.socket)
	nested := filepath.Join(base, "releases", "v2")
	if err := os.MkdirAll(nested, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(nested, filepath.Join(base, "current")); err != nil {
		t.Fatal(err)
	}

	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	pids := make(map[string]int)
	for _, socket := range []string{h.socket, filepath.Join(base, "releases", filepath.Base(h.socket))} {
		if _, err := ensureNativeServerWithNotice(ctx, socket); err != nil {
			t.Fatal(err)
		}
		status, state, err := queryDaemonStatus(ctx, socket)
		if err != nil || state != daemonRunning {
			t.Fatalf("start %s: state=%v err=%v", socket, state, err)
		}
		pids[socket] = status.PID
	}

	t.Chdir(base)
	ambiguous := "current/../" + filepath.Base(h.socket)
	for _, action := range []string{"status", "stop", "restart"} {
		var errOut bytes.Buffer
		if code := RunServer(ctx, []string{action, "--socket", ambiguous}, io.Discard, &errOut); code != 1 || !strings.Contains(errOut.String(), "ambiguous socket path") {
			t.Fatalf("%s: code=%d stderr=%s", action, code, &errOut)
		}
	}
	for socket, pid := range pids {
		status, state, err := queryDaemonStatus(ctx, socket)
		if err != nil || state != daemonRunning || status.PID != pid || status.Draining {
			t.Fatalf("ambiguous path affected %s: state=%v status=%+v err=%v", socket, state, status, err)
		}
	}
}
