package launch

import (
	"bufio"
	"crypto/rand"
	"encoding/hex"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"time"
)

const (
	codeModeMCPTokenEnv      = "MEKUGI_CODE_MODE_MCP_TOKEN"
	codeModeMCPStartDeadline = 10 * time.Second
	codeModeMCPStopGrace     = 2 * time.Second
	codeModeMCPMaxStderrBuf  = 16 * 1024
)

type boundedStartupStderr struct {
	mu      sync.Mutex
	buf     []byte
	stopped bool
}

func (b *boundedStartupStderr) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.stopped || len(b.buf) >= codeModeMCPMaxStderrBuf {
		return len(p), nil
	}
	remain := codeModeMCPMaxStderrBuf - len(b.buf)
	if len(p) > remain {
		b.buf = append(b.buf, p[:remain]...)
	} else {
		b.buf = append(b.buf, p...)
	}
	return len(p), nil
}

func (b *boundedStartupStderr) stopAndDrop() {
	b.mu.Lock()
	b.stopped = true
	b.buf = nil
	b.mu.Unlock()
}

func (b *boundedStartupStderr) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return string(b.buf)
}

type codeModeMCPReady struct {
	URL       string `json:"url"`
	FigureDir string `json:"figureDir"`
}

// startBuiltinCodeModeMCP spawns the sibling `mekugi-app-server --code-mode-mcp`
// helper so ACP agents get Mekugi's built-in Code Mode runtime (`exec`, `wait`,
// `fs`, `utils`, `figure`) without relying on any external `mekugi-mcp` service.
func startBuiltinCodeModeMCP(figureDir, workdir string) (string, string, func() error, error) {
	serverPath, err := invocationExecutable("mekugi-app-server", os.Environ(), "")
	if err != nil {
		return "", "", nil, fmt.Errorf("locate sibling mekugi-app-server for built-in code-mode MCP: %w", err)
	}

	rawToken := make([]byte, 32)
	if _, err := rand.Read(rawToken); err != nil {
		return "", "", nil, fmt.Errorf("generate built-in code-mode MCP token: %w", err)
	}
	token := hex.EncodeToString(rawToken)

	args := []string{
		"--code-mode-mcp",
		"--code-mode-mcp-listen", "127.0.0.1:0",
		"--code-mode-mcp-max-yield-ms", "300000",
	}
	if strings.TrimSpace(figureDir) != "" {
		args = append(args, "--code-mode-mcp-figure-dir", figureDir)
	}
	if strings.TrimSpace(workdir) != "" {
		args = append(args, "--code-mode-mcp-workdir", workdir)
	}

	cmd := exec.Command(serverPath, args...)
	cmd.Env = append(os.Environ(), codeModeMCPTokenEnv+"="+token)

	stdinPipe, err := cmd.StdinPipe()
	if err != nil {
		return "", "", nil, fmt.Errorf("code-mode MCP stdin pipe: %w", err)
	}
	stdoutPipe, err := cmd.StdoutPipe()
	if err != nil {
		_ = stdinPipe.Close()
		return "", "", nil, fmt.Errorf("code-mode MCP stdout pipe: %w", err)
	}
	stderrBuf := &boundedStartupStderr{}
	cmd.Stderr = stderrBuf

	if err := cmd.Start(); err != nil {
		_ = stdinPipe.Close()
		return "", "", nil, fmt.Errorf("start built-in code-mode MCP (%s): %w", serverPath, err)
	}

	waitDone := make(chan error, 1)
	go func() {
		waitDone <- cmd.Wait()
	}()

	var closeOnce sync.Once
	closeFn := func() error {
		var closeErr error
		closeOnce.Do(func() {
			_ = stdinPipe.Close()
			select {
			case err := <-waitDone:
				closeErr = err
			case <-time.After(codeModeMCPStopGrace):
				if cmd.Process != nil {
					_ = cmd.Process.Kill()
				}
				closeErr = <-waitDone
			}
		})
		return closeErr
	}

	type readResult struct {
		line string
		err  error
	}
	lineCh := make(chan readResult, 1)
	go func() {
		reader := bufio.NewReader(stdoutPipe)
		line, err := reader.ReadString('\n')
		if err != nil && (!errors.Is(err, io.EOF) || strings.TrimSpace(line) == "") {
			if errors.Is(err, io.EOF) {
				lineCh <- readResult{err: errors.New("EOF before readiness line")}
			} else {
				lineCh <- readResult{err: err}
			}
			_, _ = io.Copy(io.Discard, reader)
			return
		}
		lineCh <- readResult{line: strings.TrimSpace(line)}
		// Keep draining stdout so later helper output can never fill the pipe buffer.
		_, _ = io.Copy(io.Discard, reader)
	}()

	select {
	case res := <-lineCh:
		if res.err != nil {
			_ = closeFn()
			detail := strings.TrimSpace(stderrBuf.String())
			stderrBuf.stopAndDrop()
			if detail != "" {
				return "", "", nil, fmt.Errorf("built-in code-mode MCP failed: %w (%s)", res.err, detail)
			}
			return "", "", nil, fmt.Errorf("built-in code-mode MCP failed: %w", res.err)
		}
		stderrBuf.stopAndDrop()
		var ready codeModeMCPReady
		if err := json.Unmarshal([]byte(res.line), &ready); err != nil || ready.URL == "" {
			_ = closeFn()
			return "", "", nil, fmt.Errorf("invalid built-in code-mode MCP readiness payload %q", res.line)
		}
		return ready.URL, token, closeFn, nil
	case <-time.After(codeModeMCPStartDeadline):
		stderrBuf.stopAndDrop()
		_ = closeFn()
		return "", "", nil, fmt.Errorf("built-in code-mode MCP timed out after %s", codeModeMCPStartDeadline)
	}
}
