package acpbridge

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

const (
	stdoutBufferSize = 4 << 20  // 4 MiB initial bufio.Reader buffer for large session/list or tool outputs
	maxLineBytes     = 64 << 20 // 64 MiB upper bound per NDJSON message
	stderrTailLimit  = 4096
	initRPCTimeout   = 30 * time.Second
	shutdownGrace    = 2 * time.Second
)

type rpcMessage struct {
	JSONRPC string         `json:"jsonrpc"`
	ID      jsontext.Value `json:"id,omitzero"`
	Method  string         `json:"method,omitempty"`
	Params  jsontext.Value `json:"params,omitzero"`
	Result  jsontext.Value `json:"result,omitzero"`
	Error   *rpcError      `json:"error,omitempty"`
}

type rpcError struct {
	Code    int            `json:"code"`
	Message string         `json:"message"`
	Data    jsontext.Value `json:"data,omitzero"`
}

func (e *rpcError) Error() string { return e.Message }

type acpInitializeParams struct {
	ProtocolVersion    int                   `json:"protocolVersion"`
	ClientCapabilities acpClientCapabilities `json:"clientCapabilities"`
	ClientInfo         acpClientInfo         `json:"clientInfo"`
}

type acpClientCapabilities struct {
	FS       acpFSCapabilities `json:"fs"`
	Terminal bool              `json:"terminal"`
}

type acpFSCapabilities struct {
	ReadTextFile  bool `json:"readTextFile"`
	WriteTextFile bool `json:"writeTextFile"`
}

type acpClientInfo struct {
	Name    string `json:"name"`
	Version string `json:"version"`
}

type acpInitializeResult struct {
	ProtocolVersion   int            `json:"protocolVersion,omitzero"`
	AgentInfo         jsontext.Value `json:"agentInfo,omitzero"`
	AgentCapabilities jsontext.Value `json:"agentCapabilities,omitzero"`
	AuthMethods       jsontext.Value `json:"authMethods,omitzero"`
}

type acpAuthenticateParams struct {
	MethodID string `json:"methodId"`
}

// agentProcess owns the lifecycle of one configured ACP stdio child process.
type agentProcess struct {
	bridge *Bridge
	cfg    AgentConfig

	mu            sync.Mutex
	proc          *runningProc
	starting      chan struct{}
	everStarted   bool
	ready         bool
	lastErr       string
	agentInfo     jsontext.Value
	agentCaps     jsontext.Value
	authMethods    jsontext.Value
	catalog        jsontext.Value
	quota          *AgentQuotaSnapshot
	quotaFetchedAt time.Time
	quotaFetching  chan struct{}
	closed         bool
}

type runningProc struct {
	agent   *agentProcess
	ctx     context.Context
	cancel  context.CancelFunc
	cmd     *exec.Cmd
	stdin   io.WriteCloser
	writeMu sync.Mutex

	nextID    atomic.Int64
	pendingMu sync.Mutex
	pending   map[int64]chan rpcMessage
	exited    bool

	stderrMu sync.Mutex
	stderr   []byte

	done chan struct{}
}

func newAgentProcess(bridge *Bridge, cfg AgentConfig) *agentProcess {
	return &agentProcess{
		bridge: bridge,
		cfg:    cfg,
	}
}

func (a *agentProcess) snapshot() AgentInfo {
	a.mu.Lock()
	defer a.mu.Unlock()
	return AgentInfo{
		ID:                a.cfg.ID,
		Label:             a.cfg.Label,
		Kind:              a.cfg.Kind,
		Ready:             a.ready,
		Error:             a.lastErr,
		DefaultCwd:           a.cfg.DefaultCwd,
		ContextWindow:        a.cfg.ContextWindow,
		ContextWindowPercent: a.cfg.ContextWindowPercent,
		AgentInfo:            bytes.Clone(a.agentInfo),
		AgentCapabilities: bytes.Clone(a.agentCaps),
		AuthMethods:       bytes.Clone(a.authMethods),
		Catalog:           bytes.Clone(a.catalog),
	}
}

func (a *agentProcess) setCatalog(raw jsontext.Value) {
	if len(raw) == 0 {
		return
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	a.catalog = bytes.Clone(raw)
}

func (a *agentProcess) cachedCatalog() jsontext.Value {
	a.mu.Lock()
	defer a.mu.Unlock()
	return bytes.Clone(a.catalog)
}

// waitIfStarting waits briefly for an already-in-flight startup to finish.
func (a *agentProcess) waitIfStarting(ctx context.Context) {
	a.mu.Lock()
	ch := a.starting
	a.mu.Unlock()
	if ch == nil {
		return
	}
	select {
	case <-ch:
	case <-ctx.Done():
	}
}

// ensureProcess guarantees a live initialized child process exists, re-spawning
// cleanly if a previous process exited unexpectedly.
func (a *agentProcess) ensureProcess(ctx context.Context, retryAfterInitFailure bool) (*runningProc, error) {
	for {
		a.mu.Lock()
		if a.closed {
			a.mu.Unlock()
			return nil, errors.New("acp bridge is closed")
		}
		if a.proc != nil {
			proc := a.proc
			a.mu.Unlock()
			return proc, nil
		}
		if a.starting != nil {
			ch := a.starting
			a.mu.Unlock()
			select {
			case <-ch:
				continue
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
		if !retryAfterInitFailure && a.everStarted && a.lastErr != "" {
			errMsg := a.lastErr
			a.mu.Unlock()
			return nil, errors.New(errMsg)
		}
		ch := make(chan struct{})
		a.starting = ch
		a.mu.Unlock()

		proc, err := a.spawnAndInit()

		a.mu.Lock()
		a.everStarted = true
		if err != nil {
			if a.proc == nil {
				a.ready = false
				a.lastErr = err.Error()
			}
		}
		a.starting = nil
		close(ch)
		a.mu.Unlock()

		if err != nil {
			if proc != nil {
				// Process initialized but auto-auth failed; keep proc alive so manual authenticate can succeed.
				return proc, nil
			}
			return nil, err
		}
		return proc, nil
	}
}

func (a *agentProcess) spawnAndInit() (*runningProc, error) {
	procCtx, procCancel := context.WithCancel(a.bridge.ctx)
	cmd := exec.CommandContext(procCtx, a.cfg.Command, a.cfg.Args...)
	if a.cfg.Kind == "agy" || len(a.cfg.Env) > 0 {
		// exec.Cmd uses the last occurrence of each environment key.
		env := cmd.Environ()
		for k, v := range a.cfg.Env {
			if key := strings.TrimSpace(k); key != "" {
				env = append(env, key+"="+v)
			}
		}
		if a.cfg.Kind == "agy" {
			env = append(env, agyEnvironmentFactsEnv+"=1")
			if a.cfg.ContextWindow > 0 {
				env = append(env, agyAutoCompactOverrideEnv+"="+strconv.FormatInt(a.cfg.ContextWindow, 10))
			} else if a.cfg.ContextWindowPercent > 0 {
				env = append(env, agyAutoCompactOverrideEnv+"="+strconv.FormatFloat(a.cfg.ContextWindowPercent, 'f', -1, 64)+"%")
			}
		}
		cmd.Env = env
	}
	if a.cfg.DefaultCwd != "" {
		cmd.Dir = a.cfg.DefaultCwd
	}
	cmd.Cancel = func() error {
		if cmd.Process == nil {
			return nil
		}
		return cmd.Process.Signal(syscall.SIGTERM)
	}
	cmd.WaitDelay = shutdownGrace

	stdin, err := cmd.StdinPipe()
	if err != nil {
		procCancel()
		return nil, fmt.Errorf("create stdin pipe: %w", err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		procCancel()
		return nil, fmt.Errorf("create stdout pipe: %w", err)
	}
	stderr, err := cmd.StderrPipe()
	if err != nil {
		procCancel()
		return nil, fmt.Errorf("create stderr pipe: %w", err)
	}
	if err := cmd.Start(); err != nil {
		procCancel()
		return nil, fmt.Errorf("start %s: %w", a.cfg.Command, err)
	}

	proc := &runningProc{
		agent:   a,
		ctx:     procCtx,
		cancel:  procCancel,
		cmd:     cmd,
		stdin:   stdin,
		pending: make(map[int64]chan rpcMessage),
		done:    make(chan struct{}),
	}

	stderrDone := make(chan struct{})
	go func() {
		defer close(stderrDone)
		proc.drainStderr(stderr)
	}()

	go proc.readLoop(stdout, stderrDone)

	initCtx, stopInit := context.WithTimeout(procCtx, initRPCTimeout)
	defer stopInit()

	initParams, err := json.Marshal(&acpInitializeParams{
		ProtocolVersion: 1,
		ClientCapabilities: acpClientCapabilities{
			FS:       acpFSCapabilities{ReadTextFile: false, WriteTextFile: false},
			Terminal: false,
		},
		ClientInfo: acpClientInfo{
			Name:    "mekugi-connector",
			Version: "1.0",
		},
	})
	if err != nil {
		proc.stop()
		<-proc.done
		return nil, fmt.Errorf("encode initialize params: %w", err)
	}

	reply, err := proc.call(initCtx, "initialize", initParams)
	if err != nil {
		proc.stop()
		<-proc.done
		return nil, fmt.Errorf("initialize %s: %w", a.cfg.ID, err)
	}
	if reply.Error != nil {
		proc.stop()
		<-proc.done
		return nil, fmt.Errorf("initialize %s: %s", a.cfg.ID, reply.Error.Message)
	}

	var initRes acpInitializeResult
	if len(reply.Result) > 0 {
		if err := json.Unmarshal(reply.Result, &initRes); err != nil {
			proc.stop()
			<-proc.done
			return nil, fmt.Errorf("decode initialize result for %s: %w", a.cfg.ID, err)
		}
	}

	a.mu.Lock()
	if a.closed {
		a.mu.Unlock()
		proc.stop()
		<-proc.done
		return nil, errors.New("acp bridge is closed")
	}
	a.proc = proc
	a.agentInfo = bytes.Clone(initRes.AgentInfo)
	a.agentCaps = bytes.Clone(initRes.AgentCapabilities)
	a.authMethods = bytes.Clone(initRes.AuthMethods)
	if a.cfg.AutoAuthMethod == "" {
		a.ready = true
		a.lastErr = ""
	}
	a.mu.Unlock()

	if a.cfg.AutoAuthMethod != "" {
		authParams, _ := json.Marshal(&acpAuthenticateParams{MethodID: a.cfg.AutoAuthMethod})
		authReply, authErr := proc.call(initCtx, "authenticate", authParams)
		if authErr != nil {
			a.mu.Lock()
			if a.proc == proc {
				a.ready = false
				a.lastErr = fmt.Sprintf("authenticate: %v", authErr)
			}
			a.mu.Unlock()
			return proc, fmt.Errorf("authenticate %s: %w", a.cfg.ID, authErr)
		}
		if authReply.Error != nil {
			a.mu.Lock()
			if a.proc == proc {
				a.ready = false
				a.lastErr = fmt.Sprintf("authenticate: %s", authReply.Error.Message)
			}
			a.mu.Unlock()
			return proc, fmt.Errorf("authenticate %s: %s", a.cfg.ID, authReply.Error.Message)
		}
		a.mu.Lock()
		if a.proc == proc {
			a.ready = true
			a.lastErr = ""
		}
		a.mu.Unlock()
	}

	return proc, nil
}

// Apply only replies from the current child. A failed sign-in clears Gemini
// usage on every connected client, just like an explicit sign-out.
func (a *agentProcess) applyAuthentication(proc *runningProc, reason string, result jsontext.Value) {
	var groups []AgentQuotaGroup
	var err error
	if a.cfg.Kind == "gemini" && reason == "" {
		groups, err = parseGeminiAuthQuotaGroups(result)
	}
	var usage *AgentQuotaSnapshot
	a.mu.Lock()
	if a.proc != proc {
		a.mu.Unlock()
		return
	}
	a.ready = reason == ""
	a.lastErr = reason
	if a.cfg.Kind == "gemini" && err == nil {
		usage = a.setQuotaLocked(groups)
	}
	a.mu.Unlock()

	a.bridge.broadcast("bridge/agent/status", &struct {
		Agent AgentInfo `json:"agent"`
	}{Agent: a.snapshot()})
	if usage != nil {
		a.bridge.broadcast("bridge/agent/usage", usage)
	}
}

func (a *agentProcess) close() {
	a.mu.Lock()
	a.closed = true
	proc := a.proc
	starting := a.starting
	a.mu.Unlock()

	if proc != nil {
		proc.stop()
		<-proc.done
	}
	if starting != nil {
		<-starting
		a.mu.Lock()
		proc = a.proc
		a.mu.Unlock()
		if proc != nil {
			proc.stop()
			<-proc.done
		}
	}
}

func (p *runningProc) stop() {
	p.writeMu.Lock()
	_ = p.stdin.Close()
	p.writeMu.Unlock()
	p.cancel()
}

func (p *runningProc) drainStderr(r io.Reader) {
	buf := make([]byte, 4096)
	for {
		n, err := r.Read(buf)
		if n > 0 {
			p.stderrMu.Lock()
			p.stderr = append(p.stderr, buf[:n]...)
			if len(p.stderr) > stderrTailLimit {
				p.stderr = append(p.stderr[:0], p.stderr[len(p.stderr)-stderrTailLimit:]...)
			}
			p.stderrMu.Unlock()
		}
		if err != nil {
			return
		}
	}
}

func (p *runningProc) stderrSummary() string {
	p.stderrMu.Lock()
	defer p.stderrMu.Unlock()
	return strings.TrimSpace(string(p.stderr))
}

func (p *runningProc) writeJSON(msg *rpcMessage) error {
	data, err := json.Marshal(msg)
	if err != nil {
		return err
	}
	data = append(data, '\n')
	p.writeMu.Lock()
	defer p.writeMu.Unlock()
	_, err = p.stdin.Write(data)
	return err
}

func (p *runningProc) call(ctx context.Context, method string, params jsontext.Value) (rpcMessage, error) {
	id := p.nextID.Add(1)
	ch := make(chan rpcMessage, 1)

	p.pendingMu.Lock()
	if p.exited {
		p.pendingMu.Unlock()
		return rpcMessage{}, errors.New("agent process has exited")
	}
	p.pending[id] = ch
	p.pendingMu.Unlock()

	rawID := jsontext.Value(strconv.AppendInt(nil, id, 10))
	if err := p.writeJSON(&rpcMessage{
		JSONRPC: "2.0",
		ID:      rawID,
		Method:  method,
		Params:  params,
	}); err != nil {
		p.pendingMu.Lock()
		delete(p.pending, id)
		p.pendingMu.Unlock()
		return rpcMessage{}, err
	}

	select {
	case resp, ok := <-ch:
		if !ok {
			return rpcMessage{}, errors.New("agent process exited before responding")
		}
		return resp, nil
	case <-ctx.Done():
		p.pendingMu.Lock()
		delete(p.pending, id)
		p.pendingMu.Unlock()
		return rpcMessage{}, ctx.Err()
	}
}

func (p *runningProc) notify(method string, params jsontext.Value) error {
	return p.writeJSON(&rpcMessage{
		JSONRPC: "2.0",
		Method:  method,
		Params:  params,
	})
}

func (p *runningProc) respond(id jsontext.Value, result jsontext.Value, rpcErr *rpcError) error {
	return p.writeJSON(&rpcMessage{
		JSONRPC: "2.0",
		ID:      id,
		Result:  result,
		Error:   rpcErr,
	})
}

func (p *runningProc) readLoop(stdout io.Reader, stderrDone <-chan struct{}) {
	defer close(p.done)
	reader := bufio.NewReaderSize(stdout, stdoutBufferSize)
	for {
		line, err := readBoundedLine(reader, maxLineBytes)
		if len(line) > 0 {
			trimmed := bytes.TrimSpace(line)
			if len(trimmed) > 0 {
				var msg rpcMessage
				if uErr := json.Unmarshal(trimmed, &msg); uErr == nil {
					p.dispatch(msg)
				}
			}
		}
		if err != nil {
			break
		}
	}

	<-stderrDone
	waitErr := p.cmd.Wait()
	p.cancel()

	p.pendingMu.Lock()
	p.exited = true
	for id, ch := range p.pending {
		close(ch)
		delete(p.pending, id)
	}
	p.pendingMu.Unlock()

	exitMsg := "agent process exited"
	if waitErr != nil {
		exitMsg = fmt.Sprintf("agent process exited: %v", waitErr)
	}
	if tail := p.stderrSummary(); tail != "" {
		exitMsg = fmt.Sprintf("%s (%s)", exitMsg, tail)
	}

	a := p.agent
	a.mu.Lock()
	if a.proc == p {
		a.proc = nil
		a.ready = false
		if !a.closed {
			a.lastErr = exitMsg
		}
	}
	a.mu.Unlock()

	a.bridge.onProcessExit(a.cfg.ID, p)
}

func (p *runningProc) dispatch(msg rpcMessage) {
	if msg.Method == "" && len(msg.ID) > 0 {
		var id int64
		if err := json.Unmarshal(msg.ID, &id); err != nil {
			return
		}
		p.pendingMu.Lock()
		ch, ok := p.pending[id]
		if ok {
			delete(p.pending, id)
		}
		p.pendingMu.Unlock()
		if ok {
			ch <- msg
		}
		return
	}
	if msg.Method != "" && len(msg.ID) == 0 {
		p.agent.bridge.handleAgentNotification(p.agent.cfg.ID, msg.Method, msg.Params)
		return
	}
	if msg.Method != "" && len(msg.ID) > 0 {
		p.agent.bridge.handleAgentRequest(p.agent.cfg.ID, p, msg)
	}
}

// readBoundedLine reads one '\n'-terminated line up to limit bytes.
func readBoundedLine(r *bufio.Reader, limit int) ([]byte, error) {
	var line []byte
	for {
		frag, err := r.ReadSlice('\n')
		if len(frag) > 0 {
			if len(line)+len(frag) > limit {
				// Drain remainder of oversized line so the stream stays aligned.
				for errors.Is(err, bufio.ErrBufferFull) {
					_, err = r.ReadSlice('\n')
				}
				return nil, errors.New("acp line exceeds size limit")
			}
			line = append(line, frag...)
		}
		if !errors.Is(err, bufio.ErrBufferFull) {
			return line, err
		}
	}
}
