package launch

import (
	"cmp"
	"context"
	json "encoding/json/v2"
	"errors"
	"flag"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

const (
	defaultServerStopTimeout    = 30 * time.Second
	defaultIdleAutoStopTimeout  = 5 * time.Second
	forcedShutdownGraceTimeout  = 5 * time.Second
	forcedSecondSignalDelay     = 100 * time.Millisecond
	daemonStatusPath            = "/daemon/status"
	staleRestartCommand         = "mekugi server restart"
	daemonStatusRequestMaxBytes = 64 << 10
	daemonStatusRequestTimeout  = 2 * time.Second
)

type daemonProbeState uint8

const (
	daemonStopped daemonProbeState = iota
	daemonRunning
	daemonLegacy
)

// daemonStatusResponse mirrors Rust's DaemonStatusSnapshot from GET /daemon/status.
type daemonStatusResponse struct {
	Revision               string                    `json:"revision,omitzero"`
	PID                    int                       `json:"pid"`
	ManagedDaemon          bool                      `json:"managedDaemon"`
	Draining               bool                      `json:"draining"`
	Connections            int                       `json:"connections"`
	RunningTurns           int                       `json:"runningTurns"`
	ActiveAdmissions       int                       `json:"activeAdmissions"`
	ServerExecutable       *daemonExecutableIdentity `json:"serverExecutable,omitzero"`
	CodeModeHostExecutable *daemonExecutableIdentity `json:"codeModeHostExecutable,omitzero"`
}

func (s *daemonStatusResponse) idle() bool {
	return s != nil && s.Connections == 0 && s.RunningTurns == 0 && s.ActiveAdmissions == 0
}

func queryDaemonStatus(ctx context.Context, path string) (*daemonStatusResponse, daemonProbeState, error) {
	if err := ctx.Err(); err != nil {
		return nil, daemonStopped, err
	}
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, daemonStopped, nil
	}
	if err != nil {
		return nil, daemonStopped, err
	}
	if info.Mode()&os.ModeSymlink != 0 {
		target, statErr := os.Stat(path)
		if errors.Is(statErr, os.ErrNotExist) {
			return nil, daemonStopped, nil
		}
		if statErr != nil {
			return nil, daemonStopped, statErr
		}
		info = target
	}
	if info.Mode()&os.ModeSocket == 0 {
		return nil, daemonStopped, errors.New("native app-server socket path exists and is not a socket")
	}

	transport := controlapi.ControlTransport(path)
	defer transport.CloseIdleConnections()
	probeCtx, cancel := context.WithTimeout(ctx, daemonStatusRequestTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(probeCtx, http.MethodGet, "http://mekugi"+daemonStatusPath, nil)
	if err != nil {
		return nil, daemonStopped, err
	}
	resp, err := (&http.Client{Transport: transport}).Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return nil, daemonStopped, context.Cause(ctx)
		}
		if errors.Is(err, os.ErrNotExist) || errors.Is(err, syscall.ECONNREFUSED) {
			return nil, daemonStopped, nil
		}
		return nil, daemonStopped, fmt.Errorf("check mekugi-app-server status: %w", err)
	}
	defer resp.Body.Close()

	if resp.StatusCode == http.StatusOK {
		body, readErr := io.ReadAll(io.LimitReader(resp.Body, daemonStatusRequestMaxBytes))
		if readErr != nil {
			return nil, daemonStopped, fmt.Errorf("read mekugi-app-server status: %w", readErr)
		}
		var status daemonStatusResponse
		if unmarshalErr := json.Unmarshal(body, &status); unmarshalErr != nil {
			return nil, daemonStopped, fmt.Errorf("decode mekugi-app-server status: %w", unmarshalErr)
		}
		return &status, daemonRunning, nil
	}
	// Older pre-status daemons or minimal WS-only fixtures respond 404/400/426.
	// Confirm the WebSocket listener is genuinely accepting connections before
	// reporting legacy status.
	ready, wsErr := probeNativeAppServer(ctx, path)
	if wsErr != nil {
		return nil, daemonStopped, wsErr
	}
	if !ready {
		return nil, daemonStopped, nil
	}
	return nil, daemonLegacy, nil
}

type daemonTarget struct {
	pid      int
	identity daemonProcessIdentity
}

func resolveDaemonTarget(ctx context.Context, socket string) (*daemonTarget, error) {
	pid, err := controlapi.ControlPeerPID(ctx, socket)
	if errors.Is(err, os.ErrNotExist) || errors.Is(err, syscall.ECONNREFUSED) {
		// A draining process may have already closed its listener.
		record, err := readDaemonPIDRecord(socket)
		if err != nil || record == nil || record.ProcessIdentity == nil {
			return nil, err
		}
		matched, err := matchesProcessIdentity(record.PID, *record.ProcessIdentity)
		if err != nil || !matched {
			return nil, err
		}
		return &daemonTarget{pid: record.PID, identity: *record.ProcessIdentity}, nil
	}
	if err != nil {
		return nil, fmt.Errorf("verify app-server socket peer: %w", err)
	}
	identity, alive, err := readProcessIdentity(pid)
	if err != nil || !alive {
		return nil, err
	}
	if !identity.valid() {
		return nil, fmt.Errorf("cannot verify app-server process identity for pid %d", pid)
	}
	target := &daemonTarget{pid: pid, identity: identity}
	record, recordErr := readDaemonPIDRecord(socket)
	if recordErr == nil && record != nil && record.PID == pid &&
		record.ProcessIdentity != nil && *record.ProcessIdentity == identity {
		return target, nil
	}

	// Same-user SSH forwards also have a local peer PID. Without our launch
	// record, only accept the daemon's own protected rendezvous endpoint.
	protected, err := protectedDaemonSocketPath(ctx, socket)
	if err != nil {
		return nil, err
	}
	link, err := os.Readlink(socket)
	if err != nil || link != protected {
		return nil, errors.New("cannot verify local app-server: socket is not a native daemon endpoint")
	}
	peerPID, err := controlapi.ControlPeerPID(ctx, protected)
	if err != nil {
		return nil, err
	}
	status, state, err := queryDaemonStatus(ctx, protected)
	if err != nil {
		return nil, err
	}
	if peerPID != pid || state == daemonStopped || (state == daemonRunning && status.PID != pid) {
		return nil, errors.New("cannot verify local app-server: daemon and socket peer do not match")
	}
	return target, nil
}

func protectedDaemonSocketPath(ctx context.Context, socket string) (string, error) {
	executable, err := invocationExecutable("mekugi-app-server", os.Environ(), "")
	if err != nil {
		return "", fmt.Errorf("locate mekugi-app-server for protected socket path: %w", err)
	}
	probeCtx, cancel := context.WithTimeout(ctx, daemonStatusRequestTimeout)
	defer cancel()
	out, err := exec.CommandContext(probeCtx, executable, "--protected-socket-path", socket).Output()
	if err != nil {
		return "", fmt.Errorf("resolve protected daemon socket path: %w", err)
	}
	resolved := strings.TrimSpace(string(out))
	if resolved == "" || !filepath.IsAbs(resolved) {
		return "", fmt.Errorf("invalid protected daemon socket path %q", resolved)
	}
	return resolved, nil
}

func targetAlive(target *daemonTarget) (bool, error) {
	return matchesProcessIdentity(target.pid, target.identity)
}

func signalVerifiedTarget(target *daemonTarget, sig syscall.Signal) error {
	alive, err := targetAlive(target)
	if err != nil {
		return err
	}
	if !alive {
		return nil
	}
	err = syscall.Kill(target.pid, sig)
	if errors.Is(err, syscall.ESRCH) {
		return nil
	}
	return err
}

func waitForTargetExit(ctx context.Context, target *daemonTarget, timeout time.Duration) (bool, error) {
	deadline := time.Now().Add(timeout)
	for {
		alive, err := targetAlive(target)
		if err != nil {
			return false, err
		}
		if !alive {
			return true, nil
		}
		if time.Now().After(deadline) {
			return false, nil
		}
		if err := waitNativeAppServer(ctx); err != nil {
			return false, err
		}
	}
}

type serverStopOptions struct {
	force   bool
	timeout time.Duration
	// Only an explicit stop records its intent for reconnecting clients.
	stopLock *os.File
}

type serverStopResult struct {
	alreadyStopped bool
	stoppedPID     int
}

func stopNativeServerLocked(ctx context.Context, socket string, opts serverStopOptions) (serverStopResult, error) {
	if opts.timeout <= 0 {
		opts.timeout = defaultServerStopTimeout
	}
	target, err := resolveDaemonTarget(ctx, socket)
	if err != nil {
		return serverStopResult{}, err
	}
	if target == nil {
		if opts.stopLock != nil {
			if err := opts.stopLock.Truncate(1); err != nil {
				return serverStopResult{}, err
			}
		}
		removeDaemonPIDRecordIfMatches(socket, 0)
		return serverStopResult{alreadyStopped: true}, nil
	}

	// Stock SIGHUP requests a graceful drain even if an earlier stop already
	// signaled this process. Only an explicit --force may escalate.
	if err := signalVerifiedTarget(target, syscall.SIGHUP); err != nil {
		return serverStopResult{}, fmt.Errorf("send SIGHUP to app-server %d: %w", target.pid, err)
	}

	if opts.stopLock != nil {
		if err := opts.stopLock.Truncate(1); err != nil {
			return serverStopResult{}, err
		}
	}

	if opts.force {
		// Wait briefly for an immediate clean exit, then send SIGTERM to
		// trigger stock ShutdownState::forced() before escalating to SIGKILL.
		if exited, err := waitForTargetExit(ctx, target, forcedSecondSignalDelay); err != nil {
			return serverStopResult{}, err
		} else if !exited {
			if err := signalVerifiedTarget(target, syscall.SIGTERM); err != nil {
				return serverStopResult{}, fmt.Errorf("send forced SIGTERM to app-server %d: %w", target.pid, err)
			}
			grace := min(opts.timeout, forcedShutdownGraceTimeout)
			exited, err = waitForTargetExit(ctx, target, grace)
			if err != nil {
				return serverStopResult{}, err
			}
			if !exited {
				if err := signalVerifiedTarget(target, syscall.SIGKILL); err != nil {
					return serverStopResult{}, fmt.Errorf("send SIGKILL to app-server %d: %w", target.pid, err)
				}
				exited, err = waitForTargetExit(ctx, target, forcedShutdownGraceTimeout)
				if err != nil {
					return serverStopResult{}, err
				}
				if !exited {
					return serverStopResult{}, fmt.Errorf("app-server %d did not exit after SIGKILL", target.pid)
				}
			}
		}
	} else {
		exited, err := waitForTargetExit(ctx, target, opts.timeout)
		if err != nil {
			return serverStopResult{}, err
		}
		if !exited {
			return serverStopResult{}, fmt.Errorf("timed out after %s waiting for app-server %d to drain; retry with --force to stop immediately", opts.timeout, target.pid)
		}
	}

	removeDaemonPIDRecordIfMatches(socket, target.pid)
	return serverStopResult{
		stoppedPID: target.pid,
	}, nil
}

// restartIfIdleLocked asks the same daemon observed by the staleness check to
// close admission only if still idle. Never fall back to an unconditional signal.
func restartIfIdleLocked(ctx context.Context, socket string, lock *os.File, expectedPID int, timeout time.Duration) (int, error) {
	target, err := resolveDaemonTarget(ctx, socket)
	if err != nil || target == nil || target.pid != expectedPID {
		return 0, err
	}
	transport := controlapi.ControlTransport(socket)
	defer transport.CloseIdleConnections()
	url := fmt.Sprintf("http://mekugi/daemon/drain-if-idle/%d", expectedPID)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, nil)
	if err != nil {
		return 0, err
	}
	client := &http.Client{Transport: transport, Timeout: daemonStatusRequestTimeout}
	resp, err := client.Do(req)
	if err != nil {
		return 0, err
	}
	resp.Body.Close()
	switch resp.StatusCode {
	case http.StatusNoContent:
	case http.StatusConflict, http.StatusMethodNotAllowed, http.StatusNotFound, http.StatusBadRequest, http.StatusUpgradeRequired:
		// Busy, replaced, or a daemon without conditional drain support.
		return 0, nil
	default:
		return 0, fmt.Errorf("request idle drain: %s", resp.Status)
	}
	exited, err := waitForTargetExit(ctx, target, timeout)
	if err != nil {
		return 0, err
	}
	if !exited {
		return 0, fmt.Errorf("timed out after %s waiting for idle app-server %d to exit", timeout, target.pid)
	}
	removeDaemonPIDRecordIfMatches(socket, target.pid)
	return startManagedNativeServerLocked(ctx, socket, lock)
}

func startManagedNativeServerLocked(ctx context.Context, socket string, lock *os.File) (int, error) {
	env := os.Environ()
	executable, serverID, hostID, err := resolveCurrentBinaries(env)
	if err != nil {
		return 0, fmt.Errorf("start mekugi-app-server: %w", err)
	}
	if lock != nil {
		if err := lock.Truncate(0); err != nil {
			return 0, fmt.Errorf("clear startup stop marker: %w", err)
		}
	}
	command := exec.Command(executable, "--managed-daemon", "--listen", "unix://"+socket)
	command.Env = serverEnvironment(env)
	command.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	// Nil streams attach to the null device. The server never inherits the
	// client's terminal, descriptors, foreground process group or cancellation.
	if err := command.Start(); err != nil {
		return 0, fmt.Errorf("start mekugi-app-server: %w", err)
	}
	pid := command.Process.Pid
	exited := make(chan error, 1)
	go func() { exited <- command.Wait() }()

	record := daemonPIDRecord{
		PID:                    pid,
		ServerExecutable:       serverID,
		CodeModeHostExecutable: hostID,
	}
	if procID, alive, idErr := readProcessIdentity(pid); idErr == nil && alive && procID.valid() {
		record.ProcessIdentity = &procID
	}
	if err := writeDaemonPIDRecord(socket, record); err != nil {
		// Non-fatal: readiness probe still governs startup, though PID metadata
		// could not be persisted.
		_ = err
	}

	for {
		ready, err := probeNativeAppServer(ctx, socket)
		if err != nil {
			return 0, err
		}
		if ready {
			return pid, nil
		}
		select {
		case waitErr := <-exited:
			removeDaemonPIDRecordIfMatches(socket, pid)
			if waitErr != nil {
				return 0, fmt.Errorf("mekugi-app-server exited before readiness: %w", waitErr)
			}
			return 0, errors.New("mekugi-app-server exited before readiness")
		default:
		}
		if err := waitNativeAppServer(ctx); err != nil {
			return 0, err
		}
	}
}

func waitForDrainingDaemonLocked(ctx context.Context, socket string) error {
	target, err := resolveDaemonTarget(ctx, socket)
	if err != nil || target == nil {
		// Fall back to waiting for socket disappearance if PID is unavailable.
		for {
			_, state, probeErr := queryDaemonStatus(ctx, socket)
			if probeErr != nil {
				return probeErr
			}
			if state == daemonStopped {
				return nil
			}
			if err := waitNativeAppServer(ctx); err != nil {
				return err
			}
		}
	}
	for {
		alive, err := targetAlive(target)
		if err != nil {
			return err
		}
		if !alive {
			removeDaemonPIDRecordIfMatches(socket, target.pid)
			return nil
		}
		if err := waitNativeAppServer(ctx); err != nil {
			return err
		}
	}
}

const legacyDaemonReason = "older version (status endpoint unavailable)"

type daemonFreshness struct {
	changed []string
	// A reason prevents automatic replacement (legacy status or no launchable binary).
	reason string
}

func evaluateRunningStaleness(status *daemonStatusResponse, state daemonProbeState, socket string) daemonFreshness {
	var runningServer, runningHost *daemonExecutableIdentity
	if state == daemonRunning {
		runningServer, runningHost = status.ServerExecutable, status.CodeModeHostExecutable
	}
	if runningServer == nil {
		record, err := readDaemonPIDRecord(socket)
		if state == daemonLegacy {
			if err != nil || record == nil || record.ProcessIdentity == nil {
				return daemonFreshness{reason: legacyDaemonReason}
			}
			if matched, _ := matchesProcessIdentity(record.PID, *record.ProcessIdentity); !matched {
				return daemonFreshness{reason: legacyDaemonReason}
			}
		} else if err != nil || record == nil || record.PID != status.PID {
			record = nil
		}
		if record != nil {
			runningServer = record.ServerExecutable
			if runningHost == nil {
				runningHost = record.CodeModeHostExecutable
			}
		}
	}
	_, diskServer, diskHost, err := resolveCurrentBinaries(os.Environ())
	if err != nil && runningServer != nil {
		// PATH can differ between clients. Inspect the daemon's actual startup
		// location before concluding that the installation is gone.
		_, diskServer, diskHost, err = identitiesAtServerPath(runningServer.Path)
		switch {
		case errors.Is(err, os.ErrNotExist):
			return daemonFreshness{reason: "mekugi-app-server missing on disk"}
		case err != nil:
			return daemonFreshness{reason: fmt.Sprintf("cannot inspect mekugi-app-server: %v", err)}
		case len(staleBinaries(runningServer, runningHost, diskServer, diskHost)) != 0:
			return daemonFreshness{reason: "installation changed but replacement mekugi-app-server not found"}
		}
	}
	return daemonFreshness{changed: staleBinaries(runningServer, runningHost, diskServer, diskHost)}
}

func (f daemonFreshness) notice() string {
	if f.reason == legacyDaemonReason {
		return fmt.Sprintf("app-server is running an older version; run '%s'", staleRestartCommand)
	}
	if f.reason != "" {
		return fmt.Sprintf("app-server is running: %s; check the installation before '%s'", f.reason, staleRestartCommand)
	}
	if len(f.changed) == 0 {
		return ""
	}
	return fmt.Sprintf("app-server updated on disk (%s) — run '%s'", strings.Join(f.changed, ", "), staleRestartCommand)
}

// ensureNativeServerWithNotice ensures a native mekugi-app-server daemon is
// listening on socket. If the running managed daemon is stale and idle, it
// transparently drains and restarts it under the startup lock. If stale and
// busy (or external/legacy), it leaves the daemon untouched and returns a
// human-readable notice.
func ensureNativeServerWithNotice(ctx context.Context, socket string) (string, error) {
	if !filepath.IsAbs(socket) {
		return "", errors.New("native app-server socket path must be absolute")
	}
	lock, err := acquireNativeAppServerLock(ctx, socket)
	if err != nil {
		return "", err
	}
	defer lock.Close()

	return ensureNativeServerLocked(ctx, socket, lock, interactiveLaunch)
}

type nativeStartupIntent uint8

const (
	interactiveLaunch nativeStartupIntent = iota
	recoverConnection
)

func ensureNativeServerForReconnect(ctx context.Context, socket string) error {
	lock, err := acquireNativeAppServerLock(ctx, socket)
	if err != nil {
		return err
	}
	defer lock.Close()
	_, err = ensureNativeServerLocked(ctx, socket, lock, recoverConnection)
	return err
}

func ensureNativeServerLocked(ctx context.Context, socket string, lock *os.File, intent nativeStartupIntent) (string, error) {
	status, state, err := queryDaemonStatus(ctx, socket)
	if err != nil {
		return "", err
	}
	// The private startup lock survives daemon replacement. Empty permits
	// recovery; one byte records an explicit stop (including a pending drain).
	if intent == recoverConnection {
		info, err := lock.Stat()
		if err != nil {
			return "", err
		}
		if info.Size() != 0 && (state == daemonStopped || state == daemonRunning && status.Draining) {
			return "", errors.New("native server was explicitly stopped")
		}
	} else if err := lock.Truncate(0); err != nil {
		return "", err
	}
	if state == daemonRunning && status.Draining {
		if err := waitForDrainingDaemonLocked(ctx, socket); err != nil {
			return "", err
		}
		state = daemonStopped
		status = nil
	}
	if state == daemonStopped {
		if _, err := startManagedNativeServerLocked(ctx, socket, lock); err != nil {
			return "", err
		}
		return "", nil
	}

	freshness := evaluateRunningStaleness(status, state, socket)
	if len(freshness.changed) == 0 {
		return freshness.notice(), nil
	}
	if state == daemonRunning && status.ManagedDaemon && status.idle() {
		pid, err := restartIfIdleLocked(ctx, socket, lock, status.PID, defaultIdleAutoStopTimeout)
		if err != nil || pid != 0 {
			return "", err
		}
	}
	return freshness.notice(), nil
}

// RunServer handles `mekugi server {status|stop|restart}`.
func RunServer(ctx context.Context, args []string, stdout, stderr io.Writer) int {
	if len(args) == 0 {
		printServerUsage(stderr)
		return 2
	}
	switch args[0] {
	case "-h", "--help", "help":
		printServerUsage(stdout)
		return 0
	case "status":
		return runServerStatus(ctx, args[1:], stdout, stderr)
	case "stop":
		return runServerStop(ctx, args[1:], stdout, stderr)
	case "restart":
		return runServerRestart(ctx, args[1:], stdout, stderr)
	default:
		fmt.Fprintf(stderr, "mekugi server: unknown subcommand %q\n", args[0])
		printServerUsage(stderr)
		return 2
	}
}

func printServerUsage(w io.Writer) {
	fmt.Fprintln(w, "Usage: mekugi server status [--socket PATH]")
	fmt.Fprintln(w, "       mekugi server stop [--socket PATH] [--force] [--timeout DURATION]")
	fmt.Fprintln(w, "       mekugi server restart [--socket PATH] [--force] [--timeout DURATION] [--if-idle]")
}

func resolveServerSocketArg(socket string) (string, error) {
	if socket == "" {
		return nativeAppServerSocketPath()
	}
	// Native --listen removes .. lexically, while Unix walks up from a
	// symlink's target. Don't manage either daemon if those paths disagree.
	// Only the prefix through the last .. needs to exist: restart can still
	// create the remaining directories, and the rendezvous link stays intact.
	parts := strings.Split(socket, "/")
	for i := len(parts) - 1; i >= 0; i-- {
		if parts[i] != ".." {
			continue
		}
		prefix := strings.Join(parts[:i+1], "/")
		dir, err := os.Stat(prefix)
		if err != nil {
			return "", err
		}
		clean, err := filepath.Abs(prefix)
		if err != nil {
			return "", err
		}
		normalized, err := os.Stat(clean)
		if err != nil || !os.SameFile(dir, normalized) {
			return "", fmt.Errorf("ambiguous socket path %q: use a path without symlink/.. traversal", socket)
		}
		break
	}
	return filepath.Abs(socket)
}

func runServerStatus(ctx context.Context, args []string, stdout, stderr io.Writer) int {
	flags := flag.NewFlagSet("server status", flag.ContinueOnError)
	flags.SetOutput(stderr)
	socketFlag := flags.String("socket", "", "private app-server control socket")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if flags.NArg() != 0 {
		fmt.Fprintln(stderr, "mekugi server status: unexpected positional arguments")
		return 2
	}
	socket, err := resolveServerSocketArg(*socketFlag)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server status:", err)
		return 1
	}
	status, state, err := queryDaemonStatus(ctx, socket)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server status:", err)
		return 1
	}
	switch state {
	case daemonStopped:
		fmt.Fprintf(stdout, "status: stopped\nsocket: %s\n", socket)
		return 0
	case daemonLegacy:
		pidLine := "unknown"
		if target, targetErr := resolveDaemonTarget(ctx, socket); targetErr == nil && target != nil {
			pidLine = fmt.Sprintf("%d", target.pid)
		}
		freshness := evaluateRunningStaleness(nil, daemonLegacy, socket)
		health := "running"
		if freshness.reason != "" {
			health = fmt.Sprintf("legacy (%s)", freshness.reason)
		} else if len(freshness.changed) != 0 {
			health = fmt.Sprintf("stale (%s)", strings.Join(freshness.changed, ", "))
		}
		fmt.Fprintf(stdout, "status: %s\npid: %s\nsocket: %s\n", health, pidLine, socket)
		return 0
	case daemonRunning:
		freshness := evaluateRunningStaleness(status, daemonRunning, socket)
		health := "running (fresh)"
		switch {
		case status.Draining:
			health = "running (draining)"
		case freshness.reason != "":
			health = fmt.Sprintf("running (%s)", freshness.reason)
		case len(freshness.changed) > 0:
			health = fmt.Sprintf("running (stale: %s)", strings.Join(freshness.changed, ", "))
		}
		mode := "external"
		if status.ManagedDaemon {
			mode = "managed"
		}
		fmt.Fprintf(stdout, "status: %s\npid: %d\nmode: %s\nsocket: %s\nconnections: %d\nrunningTurns: %d\nactiveAdmissions: %d\n",
			health, status.PID, mode, socket, status.Connections, status.RunningTurns, status.ActiveAdmissions)
		fmt.Fprintf(stdout, "revision: %s\n", cmp.Or(status.Revision, "unknown"))
		if status.ServerExecutable != nil {
			fmt.Fprintf(stdout, "binary: %s\n", status.ServerExecutable.Path)
		}
		return 0
	default:
		return 1
	}
}

func runServerStop(ctx context.Context, args []string, stdout, stderr io.Writer) int {
	flags := flag.NewFlagSet("server stop", flag.ContinueOnError)
	flags.SetOutput(stderr)
	socketFlag := flags.String("socket", "", "private app-server control socket")
	force := flags.Bool("force", false, "force immediate shutdown (SIGTERM during drain, then SIGKILL fallback)")
	timeout := flags.Duration("timeout", defaultServerStopTimeout, "graceful drain timeout")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if flags.NArg() != 0 {
		fmt.Fprintln(stderr, "mekugi server stop: unexpected positional arguments")
		return 2
	}
	if *timeout <= 0 {
		fmt.Fprintln(stderr, "mekugi server stop: --timeout must be positive")
		return 2
	}
	socket, err := resolveServerSocketArg(*socketFlag)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server stop:", err)
		return 1
	}
	lock, err := acquireNativeAppServerLock(ctx, socket)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server stop:", err)
		return 1
	}
	defer lock.Close()

	result, err := stopNativeServerLocked(ctx, socket, serverStopOptions{
		force:    *force,
		stopLock: lock,
		timeout:  *timeout,
	})
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server stop:", err)
		return 1
	}
	if result.alreadyStopped {
		fmt.Fprintln(stdout, "mekugi-app-server is already stopped.")
		return 0
	}
	fmt.Fprintf(stdout, "Stopped mekugi-app-server (pid %d).\n", result.stoppedPID)
	return 0
}

func runServerRestart(ctx context.Context, args []string, stdout, stderr io.Writer) int {
	flags := flag.NewFlagSet("server restart", flag.ContinueOnError)
	flags.SetOutput(stderr)
	socketFlag := flags.String("socket", "", "private app-server control socket")
	force := flags.Bool("force", false, "force immediate shutdown before starting replacement")
	timeout := flags.Duration("timeout", defaultServerStopTimeout, "graceful drain timeout")
	ifIdle := flags.Bool("if-idle", false, "restart only if a stale managed daemon is running and idle")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if flags.NArg() != 0 {
		fmt.Fprintln(stderr, "mekugi server restart: unexpected positional arguments")
		return 2
	}
	if *timeout <= 0 {
		fmt.Fprintln(stderr, "mekugi server restart: --timeout must be positive")
		return 2
	}
	socket, err := resolveServerSocketArg(*socketFlag)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server restart:", err)
		return 1
	}
	lock, err := acquireNativeAppServerLock(ctx, socket)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server restart:", err)
		return 1
	}
	defer lock.Close()

	if *ifIdle {
		status, state, err := queryDaemonStatus(ctx, socket)
		if err != nil {
			fmt.Fprintln(stderr, "mekugi server restart:", err)
			return 1
		}
		switch state {
		case daemonStopped:
			return 0
		case daemonLegacy:
			freshness := evaluateRunningStaleness(nil, daemonLegacy, socket)
			if notice := freshness.notice(); notice != "" {
				fmt.Fprintln(stderr, "mekugi:", notice)
			}
			return 0
		case daemonRunning:
			freshness := evaluateRunningStaleness(status, daemonRunning, socket)
			if freshness.reason != "" {
				fmt.Fprintln(stderr, "mekugi:", freshness.notice())
				return 0
			}
			if len(freshness.changed) == 0 || status.Draining {
				return 0
			}
			if !status.ManagedDaemon {
				fmt.Fprintf(stderr, "mekugi: app-server binary updated on disk (%s); external daemon left running — restart it when ready\n", strings.Join(freshness.changed, ", "))
				return 0
			}
			if !status.idle() {
				fmt.Fprintf(stderr, "mekugi: %s (%d active connection(s), %d running turn(s))\n",
					freshness.notice(), status.Connections, status.RunningTurns)
				return 0
			}
			pid, err := restartIfIdleLocked(ctx, socket, lock, status.PID, min(*timeout, defaultIdleAutoStopTimeout))
			if err != nil {
				fmt.Fprintln(stderr, "mekugi server restart:", err)
				return 1
			}
			if pid == 0 {
				fmt.Fprintln(stderr, "mekugi:", freshness.notice())
				return 0
			}
			fmt.Fprintf(stdout, "Restarted idle mekugi-app-server (pid %d).\n", pid)
			return 0
		}
	}

	// Do not stop a usable daemon for an explicit restart when no replacement
	// can be launched. Startup resolves again after a potentially long drain.
	if _, err := invocationExecutable("mekugi-app-server", os.Environ(), ""); err != nil {
		fmt.Fprintln(stderr, "mekugi server restart: cannot locate replacement mekugi-app-server:", err)
		return 1
	}
	if err := lock.Truncate(0); err != nil {
		fmt.Fprintln(stderr, "mekugi server restart:", err)
		return 1
	}
	stopResult, err := stopNativeServerLocked(ctx, socket, serverStopOptions{
		force:   *force,
		timeout: *timeout,
	})
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server restart:", err)
		return 1
	}
	pid, err := startManagedNativeServerLocked(ctx, socket, lock)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi server restart:", err)
		return 1
	}
	if stopResult.alreadyStopped {
		fmt.Fprintf(stdout, "Started mekugi-app-server (pid %d).\n", pid)
	} else {
		fmt.Fprintf(stdout, "Restarted mekugi-app-server (stopped pid %d, started pid %d).\n", stopResult.stoppedPID, pid)
	}
	return 0
}
