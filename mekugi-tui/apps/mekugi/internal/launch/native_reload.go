package launch

import (
	"context"
	"fmt"
	"io"
	"os"
	"os/exec"
	"syscall"
	"time"
)

const (
	// reloadIdleDeadline bounds how long /reload waits for the app-server to
	// become idle before reloading only the terminal UI.
	reloadIdleDeadline     = 500 * time.Millisecond
	reloadIdlePollInterval = 50 * time.Millisecond
	// reloadNoticeEnv carries the previous process's reload outcome into the
	// replacement UI, which removes it before starting anything else.
	reloadNoticeEnv = "MEKUGI_RELOAD_NOTICE"
)

// nativeReload asks the process entrypoint to replace itself with argv once
// the terminal and profiling cleanup have run.
type nativeReload struct {
	argv   []string
	notice string
	state  *reloadState
}

func (r *nativeReload) Error() string { return "reload " + shellCommandString(r.argv[0], r.argv[1:]) }

// exec returns only when the replacement could not start.
func (r *nativeReload) exec(stdout io.Writer) error {
	defer r.state.printRemaining(stdout)
	path, err := exec.LookPath(r.argv[0])
	if err == nil {
		env := os.Environ()
		if r.state != nil && !r.state.empty() {
			file, saveErr := r.state.save()
			if saveErr != nil {
				r.state.printRemaining(stdout)
				r.notice = reloadNotices(r.notice, "Could not save drafts and view for reload")
			} else {
				defer os.Remove(file)
				env = append(env, reloadStateEnv+"="+file)
			}
		}
		if r.notice != "" {
			env = append(env, reloadNoticeEnv+"="+r.notice)
		}
		err = syscall.Exec(path, r.argv, env)
	}
	return fmt.Errorf("reload: %w; to continue this session, run:\n  %s", err, shellCommandString(r.argv[0], r.argv[1:]))
}

// takeReloadNotice consumes the notice left by /reload so neither the
// app-server nor commands launched later inherit it.
func takeReloadNotice() string {
	notice := os.Getenv(reloadNoticeEnv)
	_ = os.Unsetenv(reloadNoticeEnv)
	return notice
}

// reloadNativeServer restarts the managed app-server if it becomes idle within
// reloadIdleDeadline. It returns a notice when only the UI will reload.
func reloadNativeServer(ctx context.Context, socket string) string {
	lock, err := acquireNativeAppServerLock(ctx, socket)
	if err != nil {
		return "Reloaded the UI only; app-server reload failed: " + err.Error()
	}
	defer lock.Close()
	deadline := time.Now().Add(reloadIdleDeadline)
	for {
		status, state, err := queryDaemonStatus(ctx, socket)
		if err != nil {
			return "Reloaded the UI only; app-server reload failed: " + err.Error()
		}
		switch state {
		case daemonStopped:
			// The replacement launch starts the installed app-server.
			return ""
		case daemonLegacy:
			return "Reloaded the UI only; the running app-server predates idle restarts"
		case daemonRunning:
		}
		if !status.ManagedDaemon {
			return "Reloaded the UI only; the external app-server keeps running"
		}
		if status.Draining {
			// The replacement launch waits for the drain and starts a new server.
			return ""
		}
		if status.idle() {
			pid, err := restartIfIdleLocked(ctx, socket, lock, status.PID, defaultIdleAutoStopTimeout)
			if err != nil {
				return "Reloaded the UI only; app-server reload failed: " + err.Error()
			}
			if pid != 0 {
				return ""
			}
		}
		remaining := time.Until(deadline)
		if remaining <= 0 {
			return fmt.Sprintf("Reloaded the UI only; app-server stayed busy (%d connection(s), %d running turn(s))", status.Connections, status.RunningTurns)
		}
		select {
		case <-ctx.Done():
			return "Reloaded the UI only; app-server reload canceled"
		case <-time.After(min(remaining, reloadIdlePollInterval)):
		}
	}
}
