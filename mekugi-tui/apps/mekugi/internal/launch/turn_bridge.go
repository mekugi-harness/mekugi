package launch

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"
)

const (
	turnBridgeTokenEnv      = "MEKUGI_TURN_BRIDGE_TOKEN"
	turnBridgeReadyPrefix   = "Turn bridge listening on "
	turnBridgeStartDeadline = 10 * time.Second
	turnBridgeStopGrace     = 5 * time.Second
)

type turnBridgeProcess struct {
	addr    string
	done    <-chan struct{}
	exitErr func() error
	close   func() error
}

func readTurnBridgeToken(path string) (string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return "", fmt.Errorf("read turn bridge token file: %w", err)
	}
	var bareLines []string
	for line := range strings.SplitSeq(string(data), "\n") {
		trimmed := strings.TrimSpace(line)
		if trimmed == "" || strings.HasPrefix(trimmed, "#") {
			continue
		}
		candidate := strings.TrimPrefix(trimmed, "export ")
		if key, val, ok := strings.Cut(candidate, "="); ok && strings.TrimSpace(key) == turnBridgeTokenEnv {
			token := unquoteEnvValue(strings.TrimSpace(val))
			if token == "" {
				return "", fmt.Errorf("empty %s in turn bridge token file", turnBridgeTokenEnv)
			}
			return token, nil
		}
		bareLines = append(bareLines, trimmed)
	}
	if len(bareLines) == 1 && !strings.Contains(bareLines[0], "=") {
		return bareLines[0], nil
	}
	return "", fmt.Errorf("turn bridge token file %s must contain a token or %s=...", path, turnBridgeTokenEnv)
}

func unquoteEnvValue(val string) string {
	if len(val) >= 2 && ((val[0] == '"' && val[len(val)-1] == '"') || (val[0] == '\'' && val[len(val)-1] == '\'')) {
		return val[1 : len(val)-1]
	}
	return val
}

func turnBridgeStateDir() (string, error) {
	base := strings.TrimSpace(os.Getenv("XDG_STATE_HOME"))
	if base == "" {
		if home, err := os.UserHomeDir(); err == nil && home != "" {
			base = filepath.Join(home, ".local", "state")
		} else {
			base = os.TempDir()
		}
	}
	dir := filepath.Join(base, "mekugi-turn-bridge")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", fmt.Errorf("create turn bridge state dir: %w", err)
	}
	return dir, nil
}

func filterEnv(env []string, drop ...string) []string {
	out := make([]string, 0, len(env))
	for _, entry := range env {
		key, _, ok := strings.Cut(entry, "=")
		if !ok {
			continue
		}
		skip := false
		for _, name := range drop {
			if key == name {
				skip = true
				break
			}
		}
		if !skip {
			out = append(out, entry)
		}
	}
	return out
}

func startTurnBridge(listenAddr, tokenFile string, stderr io.Writer) (*turnBridgeProcess, error) {
	token, err := readTurnBridgeToken(tokenFile)
	if err != nil {
		return nil, err
	}
	serverPath, err := invocationExecutable("mekugi-app-server", os.Environ(), "")
	if err != nil {
		return nil, fmt.Errorf("locate sibling mekugi-app-server for turn bridge: %w", err)
	}
	stateDir, err := turnBridgeStateDir()
	if err != nil {
		return nil, err
	}

	cmd := exec.Command(serverPath, "--turn-bridge-listen", listenAddr)
	cmd.Env = append(
		filterEnv(os.Environ(), turnBridgeTokenEnv, "CODEX_HOME"),
		turnBridgeTokenEnv+"="+token,
		"CODEX_HOME="+stateDir,
	)

	stderrPipe, err := cmd.StderrPipe()
	if err != nil {
		return nil, fmt.Errorf("turn bridge stderr pipe: %w", err)
	}
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("start turn bridge (%s): %w", serverPath, err)
	}

	waitDone := make(chan struct{})
	var waitErr error
	go func() {
		waitErr = cmd.Wait()
		close(waitDone)
	}()

	var closeOnce sync.Once
	closeFn := func() error {
		var closeErr error
		closeOnce.Do(func() {
			if cmd.Process != nil {
				_ = cmd.Process.Signal(syscall.SIGTERM)
			}
			select {
			case <-waitDone:
				closeErr = waitErr
			case <-time.After(turnBridgeStopGrace):
				if cmd.Process != nil {
					_ = cmd.Process.Kill()
				}
				<-waitDone
				closeErr = waitErr
			}
		})
		return closeErr
	}

	type readyResult struct {
		addr   string
		detail string
		err    error
	}
	readyCh := make(chan readyResult, 1)
	go func() {
		reader := bufio.NewReader(stderrPipe)
		var startupLines []string
		for {
			line, err := reader.ReadString('\n')
			trimmed := strings.TrimSpace(line)
			if addr, ok := strings.CutPrefix(trimmed, turnBridgeReadyPrefix); ok {
				readyCh <- readyResult{addr: strings.TrimSpace(addr)}
				if stderr != nil {
					_, _ = io.Copy(stderr, reader)
				} else {
					_, _ = io.Copy(io.Discard, reader)
				}
				return
			}
			if trimmed != "" && len(startupLines) < 16 {
				startupLines = append(startupLines, trimmed)
			}
			if err != nil {
				if errors.Is(err, io.EOF) {
					readyCh <- readyResult{
						detail: strings.Join(startupLines, "; "),
						err:    errors.New("exited before readiness line"),
					}
				} else {
					readyCh <- readyResult{
						detail: strings.Join(startupLines, "; "),
						err:    err,
					}
				}
				return
			}
		}
	}()

	select {
	case res := <-readyCh:
		if res.err != nil {
			_ = closeFn()
			if res.detail != "" {
				return nil, fmt.Errorf("turn bridge failed: %w (%s)", res.err, res.detail)
			}
			return nil, fmt.Errorf("turn bridge failed: %w", res.err)
		}
		return &turnBridgeProcess{
			addr:    res.addr,
			done:    waitDone,
			exitErr: func() error { return waitErr },
			close:   closeFn,
		}, nil
	case <-time.After(turnBridgeStartDeadline):
		_ = closeFn()
		return nil, fmt.Errorf("turn bridge timed out after %s", turnBridgeStartDeadline)
	}
}
