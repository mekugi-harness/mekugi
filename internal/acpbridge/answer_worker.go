package acpbridge

import (
	"bufio"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"os/exec"
	"sync"
	"time"
)

// One pipe per connector, shared by opaque answer IDs. Only the IPC lock
// spans a round trip. Neither the agent reader nor Bridge.mu waits for it.
type answerWorker struct {
	mu    sync.Mutex
	cmd   *exec.Cmd
	in    io.WriteCloser
	out   *bufio.Reader
	seq   uint64
	epoch uint64
}

type answerPatch struct {
	Revision int    `json:"revision"`
	Start    int    `json:"start"`
	Remove   int    `json:"remove"`
	Insert   string `json:"insert"`
}

type answerTail struct {
	Revision int    `json:"revision"`
	View     string `json:"view"`
}

type answerDelta struct {
	Pending   int          `json:"pending"`
	TextDelta string       `json:"textDelta,omitempty"`
	UI        *answerPatch `json:"ui,omitempty"`
	Reset     bool         `json:"reset,omitzero"`
	Clear     bool         `json:"clear,omitzero"`
	Errors    []string     `json:"errors,omitempty"`
}

func (w *answerWorker) stopLocked() {
	if w.cmd != nil {
		_ = w.in.Close()
		_ = w.cmd.Process.Kill()
		_ = w.cmd.Wait()
		w.cmd, w.in, w.out = nil, nil, nil
	}
}

func (w *answerWorker) close() {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.stopLocked()
}

func (w *answerWorker) startLocked(ctx context.Context, bin string) bool {
	if w.cmd != nil {
		return true
	}
	if ctx.Err() != nil || bin == "" {
		return false
	}
	cmd := exec.CommandContext(ctx, bin, "--answer-ui-worker")
	in, err := cmd.StdinPipe()
	if err != nil {
		return false
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		_ = in.Close()
		return false
	}
	if err = cmd.Start(); err != nil {
		return false
	}
	w.cmd, w.in, w.out = cmd, in, bufio.NewReader(out)
	w.epoch++
	return true
}

type answerBatch struct {
	id, source     string
	epoch          uint64
	offset         int
	finish, cancel bool
}

// Epoch zero or a lost pipe invalidates every old patch base. Rehydrate
// just the affected item from its original, never from projected Markdown.
func (b *Bridge) compileBatch(batch answerBatch) (answerDelta, uint64) {
	w := &b.compiler
	w.mu.Lock()
	defer w.mu.Unlock()
	for attempt := 0; attempt < 2 && w.startLocked(b.ctx, b.answerBin); attempt++ {
		replace := batch.epoch != w.epoch
		method, text := "append", batch.source[batch.offset:]
		switch {
		case replace && batch.finish:
			method, text = "complete", batch.source
		case replace:
			method, text = "replace", batch.source
		case batch.cancel:
			method = "cancel"
		case batch.finish:
			method = "finish"
		}
		if result, ok := w.callLocked(method, batch.id, text); ok {
			result.Reset = result.Reset || replace
			return result, w.epoch
		}
		w.stopLocked()
		if replace {
			break
		}
	}
	return answerDelta{}, 0
}

func (w *answerWorker) callLocked(method, stream, text string) (answerDelta, bool) {
	w.seq++
	params, err := json.Marshal(&struct {
		Stream string `json:"stream"`
		Text   string `json:"text"`
	}{stream, text})
	if err != nil {
		return answerDelta{}, false
	}
	id, _ := json.Marshal(w.seq)
	request := rpcMessage{JSONRPC: "2.0", ID: id, Method: method, Params: params}
	proc := w.cmd.Process
	timeout := time.AfterFunc(3*time.Second, func() { _ = proc.Kill() })
	defer timeout.Stop()
	if err := json.MarshalEncode(jsontext.NewEncoder(w.in), &request); err != nil {
		return answerDelta{}, false
	}
	line, err := readBoundedLine(w.out, maxLineBytes)
	var reply struct {
		ID     uint64       `json:"id"`
		Result *answerDelta `json:"result"`
	}
	if err != nil || json.Unmarshal(line, &reply) != nil || reply.ID != w.seq || reply.Result == nil {
		return answerDelta{}, false
	}
	return *reply.Result, true
}
