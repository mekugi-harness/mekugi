package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"strings"
	"testing"
	"time"
)

func answerTestBridge(t *testing.T, bin string) (*Bridge, sessionKey, *sessionState, *wsClient) {
	t.Helper()
	b, err := New(Config{EnvironmentFactsBin: bin})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = b.Close() })
	key := sessionKey{"acp", "test"}
	ctx, cancel := context.WithCancel(t.Context())
	t.Cleanup(cancel)
	client := &wsClient{ctx: ctx, cancel: cancel, notifyCh: make(chan struct{}, 1)}
	b.mu.Lock()
	s := b.getOrCreateSessionLocked(key)
	s.activeTurn = true
	s.subscribers[client] = struct{}{}
	b.mu.Unlock()
	return b, key, s, client
}

func sendAnswer(t *testing.T, b *Bridge, key sessionKey, op, text string) {
	t.Helper()
	raw, err := json.Marshal(map[string]any{"sessionId": key.sessionID, "update": map[string]any{"sessionUpdate": "agent_message_chunk", "operation": op, "answerId": "answer", "content": map[string]string{"type": "text", "text": text}}})
	if err != nil {
		t.Fatal(err)
	}
	b.handleAgentNotification(key.agentID, "session/update", raw)
}

func TestAnswerUnavailableWorkerAndSpoof(t *testing.T) {
	b, key, s, _ := answerTestBridge(t, t.TempDir()+"/not-installed")
	sendAnswer(t, b, key, "append", "ordinary ")
	sendAnswer(t, b, key, "append", "paragraph")
	b.mu.Lock()
	if len(s.items) != 1 || s.items[0].Text != "ordinary paragraph" || s.items[0].answer.stream != "" {
		t.Error("prose was buffered")
	}
	b.mu.Unlock()
	sendAnswer(t, b, key, "replace", "edited\n```mekugi-view\n{}\n```\n")
	b.mu.Lock()
	defer b.mu.Unlock()
	b.finishAnswersLocked(s, true)
	it := s.items[0]
	if it.Streaming || it.UI != nil || strings.Contains(it.Text, "mekugi-view") || !strings.HasPrefix(it.Text, "edited") {
		t.Errorf("unsafe fallback: %+v", it)
	}
}

func TestAnswerWorkerFallbackStreamsOnlyNewText(t *testing.T) {
	b, key, s, client := answerTestBridge(t, t.TempDir()+"/not-installed")
	prefix := strings.Repeat("text ", 1024) + "\n```"
	sendAnswer(t, b, key, "append", prefix+"mekugi-")
	deadline := time.After(5 * time.Second)
	for {
		select {
		case <-client.notifyCh:
			client.drainBatch()
			b.mu.Lock()
			it := s.items[0]
			b.mu.Unlock()
			if it.Text == "" {
				continue
			}
			if it.Text != prefix {
				t.Fatalf("premature fallback: %q", it.Text)
			}
			sendAnswer(t, b, key, "append", "view\n{}\n```\nmek")
			b.mu.Lock()
			b.finishAnswersLocked(s, false)
			final := s.items[0]
			b.mu.Unlock()
			if final.Generation != it.Generation || final.Text != prefix+"mekugi\\-view\n{}\n```\nmek" {
				t.Fatal("fallback replaced prior content or exposed a forged view")
			}
			for _, wire := range client.drainBatch() {
				if len(wire) >= len(prefix) {
					t.Fatal("fallback retransmitted the prefix")
				}
			}
			return
		case <-deadline:
			t.Fatal("missing fallback")
		}
	}
}

func TestCancelledPromptCannotDrainDuringAnswerSettlement(t *testing.T) {
	b, key, s, client := answerTestBridge(t, "")
	job := &answerSource{settle: make(chan bool, 1), done: make(chan struct{})}
	b.mu.Lock()
	s.activePrompts = 1
	s.answers = []*answerSource{job}
	s.queued = []QueuedMessage{{Text: "keep"}}
	gen := s.turnGen
	b.mu.Unlock()

	done := make(chan struct{})
	go func() {
		b.mu.Lock()
		b.cancelTurnLocked(key, s, []byte(`{"stopReason":"cancelled"}`), "")
		b.mu.Unlock()
		close(done)
	}()
	if !<-job.settle {
		t.Error("not cancelled")
	}
	b.finishPromptAndMaybeDrain(&agentProcess{}, nil, key, gen, rpcMessage{Result: []byte(`{"stopReason":"cancelled"}`)}, nil)
	if len(client.drainBatch()) != 0 {
		t.Error("completion published before cancellation settled")
	}
	close(job.done)
	<-done
	if len(s.queued) != 1 || s.activeTurn || len(client.drainBatch()) != 1 {
		t.Error("expected one terminal event and preserved queue")
	}
}

func TestAnswerSettlementReleasesAllDrafts(t *testing.T) {
	b, key, s, _ := answerTestBridge(t, t.TempDir()+"/not-installed")
	sendAnswer(t, b, key, "append", "plain first")
	b.handleAgentNotification(key.agentID, "session/update", []byte(`{"sessionId":"test","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}}`))
	sendAnswer(t, b, key, "append", " paragraph")
	b.mu.Lock()
	b.finishAnswersLocked(s, false)
	b.mu.Unlock()

	// A reused provider ID in a later turn must not reopen a settled item.
	sendAnswer(t, b, key, "append", "second `answer`")
	b.mu.Lock()
	defer b.mu.Unlock()
	b.finishAnswersLocked(s, false)
	if len(s.items) != 3 || s.items[0].Text != "plain first paragraph" || s.items[2].Text != "second `answer`" {
		t.Fatalf("unexpected transcript: %+v", s.items)
	}
	for _, item := range s.items {
		if item.Streaming || item.answer != nil {
			t.Errorf("retained draft on %s", item.ID)
		}
	}
}

func TestNativeAnswerWorkerBridge(t *testing.T) {
	bin := os.Getenv("MEKUGI_ANSWER_TEST_BIN")
	if bin == "" {
		t.Skip("set MEKUGI_ANSWER_TEST_BIN to the staged mekugi-app-server")
	}
	b, key, s, client := answerTestBridge(t, bin)
	waitTail := func(want string) sessionItem {
		t.Helper()
		deadline := time.After(8 * time.Second)
		for {
			select {
			case <-client.notifyCh:
				client.drainBatch()
				b.mu.Lock()
				it := s.items[0]
				b.mu.Unlock()
				if it.UI != nil && strings.Contains(it.UI.View, want) {
					return it
				}
			case <-deadline:
				t.Fatalf("no tail %q", want)
			}
		}
	}
	const prefix = "hello\n```mekugi-ui\n<Text>"
	sendAnswer(t, b, key, "append", prefix+"₹42")
	first := waitTail("₹42")
	sendAnswer(t, b, key, "append", "💙")
	next := waitTail("₹42💙")
	if next.Sequence != first.Sequence+1 || next.UI.Revision != first.UI.Revision+1 || next.Generation != first.Generation {
		t.Fatal("not incremental")
	}
	// Two live sessions share the same pipe but have separate patch bases.
	other := sessionKey{"agy", "other"}
	b.mu.Lock()
	otherSess := b.getOrCreateSessionLocked(other)
	otherSess.activeTurn = true
	b.mu.Unlock()
	sendAnswer(t, b, other, "append", prefix+"other</Text>\n```")
	b.mu.Lock()
	b.finishAnswersLocked(otherSess, false)
	got := otherSess.items[0]
	b.mu.Unlock()
	if !strings.Contains(got.Text, "mekugi-view") || strings.Contains(got.Text, "42") {
		t.Fatalf("cross-session result %s", got.Text)
	}
	b.compiler.mu.Lock()
	err := b.compiler.cmd.Process.Kill()
	b.compiler.mu.Unlock()
	if err != nil {
		t.Fatal(err)
	}
	sendAnswer(t, b, key, "append", "!")
	restarted := waitTail("₹42💙!")
	if restarted.Generation <= next.Generation {
		t.Fatal("stale generation")
	}
	sendAnswer(t, b, key, "replace", prefix+"₹40")
	revised := waitTail("₹40")
	if revised.Generation <= restarted.Generation || revised.ID != first.ID {
		t.Fatal("lost item identity or base")
	}
	const suffix = "</Text>\n```\nend"
	sendAnswer(t, b, key, "append", suffix)
	b.mu.Lock()
	b.finishAnswersLocked(s, false)
	final := s.items[0]
	s.activeTurn = false
	s.loading = true
	s.staging = &sessionTranscript{}
	b.mu.Unlock()
	if final.Streaming || final.UI != nil || !strings.Contains(final.Text, "mekugi-view") || !strings.Contains(final.Text, "₹40") || strings.Contains(final.Text, "42") || !strings.HasSuffix(final.Text, "end") {
		t.Fatalf("bad finish: %+v", final)
	}

	// A history load must reproduce the revised view without a live draft.
	sendAnswer(t, b, key, "append", prefix+"₹40"+suffix)
	b.mu.Lock()
	defer b.mu.Unlock()
	b.finishHistoryLocked(s.staging)
	replay := s.staging.items[0]
	if replay.Text != final.Text || replay.answer != nil || replay.Streaming || replay.UI != nil {
		t.Fatalf("bad replay: %+v", replay)
	}
}

func TestHistoryImportsSavedFigureAcrossChunks(t *testing.T) {
	b, key, s, _ := answerTestBridge(t, "")
	b.mu.Lock()
	s.activeTurn = false
	s.loading = true
	s.staging = &sessionTranscript{}
	b.mu.Unlock()

	const example = "~~~\n[Example](mekugi:figure/example)\n~~~\n"
	sendAnswer(t, b, key, "append", example+"Report\n[Figure: Data](mekugi:fig")
	sendAnswer(t, b, key, "append", "ure/fig_0123456789abcdef)\nDone")
	b.mu.Lock()
	defer b.mu.Unlock()
	b.finishHistoryLocked(s.staging)
	if got := s.staging.items[0].Text; got != example+"Report\n<MekugiFigure id=\"fig_0123456789abcdef\" label=\"Figure: Data\" />\nDone" {
		t.Fatalf("unexpected history: %q", got)
	}
}

func TestPrependPromptNotice(t *testing.T) {
	orig := jsontext.Value(`{"sessionId":"s1","prompt":[{"type":"text","text":"hello"}]}`)
	updated, ok := prependPromptNotice(orig, "[mekugi-ui error]")
	if !ok {
		t.Fatal("expected prependPromptNotice to succeed")
	}
	if !strings.Contains(string(updated), "[mekugi-ui error]") || !strings.Contains(string(updated), "hello") {
		t.Fatalf("unexpected updated payload: %s", string(updated))
	}
	if strings.Contains(string(orig), "[mekugi-ui error]") {
		t.Fatal("original payload must not be mutated")
	}
}
