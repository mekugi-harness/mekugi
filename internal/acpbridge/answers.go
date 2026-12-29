package acpbridge

import (
	"crypto/rand"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"strconv"
	"strings"
	"time"
)

// Keep the provider source only until the turn or history load settles.
// Plain Markdown shares the builder's string with the transcript.
type answerSource struct {
	strings.Builder
	projected  strings.Builder
	providerID string
	messageID  string
	candidate  string
	index      int
	stream     string
	version    uint64
	dirty      chan struct{}
	settle     chan bool
	done       chan struct{}
}

type answerUpdate struct {
	SessionUpdate string `json:"sessionUpdate"`
	ItemID        string `json:"itemId"`
	Generation    uint64 `json:"generation"`
	Sequence      uint64 `json:"sequence"`
	Content       struct {
		Type string `json:"type"`
		Text string `json:"text"`
	} `json:"content"`
	UI        *answerPatch `json:"ui,omitempty"`
	Reset     bool         `json:"reset,omitzero"`
	Clear     bool         `json:"clear,omitzero"`
	Streaming bool         `json:"streaming"`
}

func (s *sessionState) appendAnswerLocked(items *[]sessionItem, raw jsontext.Value) *updateSideEffect {
	var u struct {
		Content   jsontext.Value `json:"content"`
		Operation string         `json:"operation"`
		AnswerID  string         `json:"answerId"`
		MessageID string         `json:"messageId"`
		Candidate string         `json:"candidateId"`
	}
	if json.Unmarshal(raw, &u) != nil {
		return nil
	}
	text, _ := extractContentChunk(u.Content)
	replace := u.Operation == "replace"
	if text == "" && !replace {
		return nil
	}
	if s.turnCancelled && !s.loading && !s.activeTurn {
		return &updateSideEffect{discardAnswer: true}
	}
	drafts := &s.answers
	if s.staging != nil {
		drafts = &s.staging.answers
	}
	stepIndex := parseAgyStepID(u.MessageID)
	var src *answerSource
	if n := len(*drafts); n > 0 {
		last := (*drafts)[n-1]
		sameMessage := last.messageID == "" || u.MessageID == "" || last.messageID == u.MessageID
		// A named answer can span an intervening thought or tool update.
		if sameMessage && last.providerID == u.AnswerID && (u.AnswerID != "" || last.index == len(*items)-1) {
			src = last
		}
	}
	if src == nil {
		src = &answerSource{providerID: u.AnswerID, messageID: u.MessageID, index: len(*items)}
		*drafts = append(*drafts, src)
		*items = append(*items, sessionItem{Kind: "assistant", ID: "a-" + strconv.Itoa(src.index), answer: src, Generation: 1, stepIndex: stepIndex})
	}
	it := &(*items)[src.index]
	if src.messageID == "" && u.MessageID != "" {
		src.messageID = u.MessageID
	}
	if it.stepIndex == 0 && stepIndex > 0 {
		it.stepIndex = stepIndex
	}
	if replace && strings.HasPrefix(text, src.String()) && (u.Candidate == "" || src.candidate == u.Candidate) {
		text = text[src.Len():]
		replace = false
	}
	if replace {
		src.Reset()
		src.version++
	}
	if u.Candidate != "" {
		src.candidate = u.Candidate
	}
	src.WriteString(text)
	it.Streaming = s.activeTurn && s.staging == nil
	// No parser, timer or IPC on ordinary Markdown. Once a delimiter can
	// occur, let Rust handle all fence decisions, including split tokens.
	if src.stream == "" {
		if !strings.ContainsAny(text, "`~") {
			it.Text = src.String()
			update := it.nextAnswerUpdate(answerDelta{TextDelta: text, Reset: replace})
			return &updateSideEffect{answer: it, immediate: &update}
		}
		src.stream = rand.Text()
	}
	return &updateSideEffect{answer: it}
}

func (it *sessionItem) applyAnswer(d answerDelta) answerUpdate {
	if d.Reset {
		it.answer.projected.Reset()
	}
	if d.Reset || d.Clear {
		it.UI = nil
	}
	if d.Reset || d.TextDelta != "" {
		it.answer.projected.WriteString(d.TextDelta)
		it.Text = it.answer.projected.String()
	}
	if p := d.UI; p != nil {
		var base answerTail
		if it.UI != nil {
			base = *it.UI
		}
		base.View = base.View[:p.Start] + p.Insert + base.View[p.Start+p.Remove:]
		base.Revision = p.Revision
		it.UI = &base
	}
	return it.nextAnswerUpdate(d)
}

func (it *sessionItem) nextAnswerUpdate(d answerDelta) answerUpdate {
	if d.Reset {
		it.Generation++
		it.Sequence = 0
	}
	it.Sequence++
	u := answerUpdate{
		SessionUpdate: "agent_message_chunk", ItemID: it.ID,
		Generation: it.Generation, Sequence: it.Sequence, Streaming: it.Streaming,
		Reset: d.Reset, Clear: d.Clear, UI: d.UI,
	}
	u.Content.Type = "text"
	u.Content.Text = d.TextDelta
	return u
}

func (s *sessionState) sendAnswerLocked(key sessionKey, update answerUpdate) {
	if s.loading {
		return
	}
	params := struct {
		AgentID   string       `json:"agentId"`
		SessionID string       `json:"sessionId"`
		Update    answerUpdate `json:"update"`
	}{key.agentID, key.sessionID, update}
	if raw, wire := encodeNotification("session/update", &params); wire != nil {
		s.publishUpdateLocked(raw, wire)
	}
}

func (s *sessionState) publishUpdateLocked(params, wire jsontext.Value) {
	if s.activeTurn {
		s.lastActivityAt = time.Now()
		if len(s.bufferedUpdates) >= maxBufferedUpdates {
			copy(s.bufferedUpdates, s.bufferedUpdates[1:])
			s.bufferedUpdates = s.bufferedUpdates[:maxBufferedUpdates-1]
		}
		s.bufferedUpdates = append(s.bufferedUpdates, params)
	}
	for client := range s.subscribers {
		client.trySend(wire)
	}
}

func (b *Bridge) queueAnswerLocked(key sessionKey, s *sessionState, e *updateSideEffect) {
	it := e.answer
	if e.immediate != nil {
		s.sendAnswerLocked(key, *e.immediate)
		return
	}
	if s.loading || b.closed {
		return
	}
	src := it.answer
	if src.done == nil {
		// Reserve transcript order even if a tool arrives before the first paint.
		if it.Sequence == 0 {
			s.sendAnswerLocked(key, it.applyAnswer(answerDelta{}))
		}
		src.dirty = make(chan struct{}, 1)
		src.settle = make(chan bool, 1)
		src.done = make(chan struct{})
		b.turnWG.Go(func() { b.runAnswer(key, s, src) })
	}
	select {
	case src.dirty <- struct{}{}:
	default:
	}
}

func (src *answerSource) item(items []sessionItem) *sessionItem {
	if src.index >= len(items) || items[src.index].answer != src {
		return nil
	}
	return &items[src.index]
}

// Agent readers only set a dirty bit. At most one request per item is
// outstanding; normal settlement bypasses the preview clock.
func (b *Bridge) runAnswer(key sessionKey, s *sessionState, src *answerSource) {
	defer close(src.done)
	var offset, committed int
	var fallback bool
	var epoch, version uint64
	for {
		var finish, cancel bool
		select {
		case <-b.ctx.Done():
			return
		case cancel = <-src.settle:
			finish = true
		case <-src.dirty:
			select {
			case <-b.ctx.Done():
				return
			case cancel = <-src.settle:
				finish = true
			case <-time.After(33 * time.Millisecond):
			}
		}
		b.mu.Lock()
		if b.sessions[key] != s || src.item(s.items) == nil {
			b.mu.Unlock()
			return
		}
		if version != src.version {
			epoch = 0
			offset = 0
			committed = 0
			fallback = false
			version = src.version
		}
		source := src.String()
		b.mu.Unlock()
		if !finish && offset == len(source) && epoch != 0 {
			continue
		}
		delta, newEpoch := b.compileBatch(answerBatch{id: src.stream, source: source, epoch: epoch, offset: offset, finish: finish, cancel: cancel})
		b.mu.Lock()
		it := src.item(s.items)
		if b.sessions[key] != s || it == nil {
			b.mu.Unlock()
			return
		}
		if src.version == version {
			if newEpoch == 0 {
				// The worker is optional. Never interpret provider-supplied frozen data.
				end := len(source)
				if !finish {
					// Hold a possible partial token until the next chunk.
					for n := min(len(viewToken)-1, end-committed); n > 0; n-- {
						if strings.HasSuffix(source, viewToken[:n]) {
							end -= n
							break
						}
					}
				}
				delta = answerDelta{Reset: !fallback && epoch == 0, Clear: epoch != 0, TextDelta: literalAnswer(source[committed:end])}
				committed = end
			}
			fallback = newEpoch == 0
			if len(delta.Errors) > 0 {
				s.pendingUIErrors = append(s.pendingUIErrors, delta.Errors...)
			}
			it.Streaming = !finish
			if finish || delta.Reset || delta.Clear || delta.UI != nil || delta.TextDelta != "" {
				s.sendAnswerLocked(key, it.applyAnswer(delta))
			}
			if newEpoch != 0 {
				committed = len(source) - delta.Pending
			}
		}
		b.mu.Unlock()
		if finish {
			return
		}
		epoch, offset = newEpoch, len(source)
	}
}

const viewToken = "mekugi-view"

func literalAnswer(source string) string {
	return strings.ReplaceAll(source, viewToken, "mekugi\\-view")
}

// A terminal event is a barrier. Drop the bridge lock while waiting so
// other sessions, permission responses and snapshots remain independent.
func (b *Bridge) finishAnswersLocked(s *sessionState, cancel bool) {
	jobs := s.answers
	s.answers = nil
	for _, src := range jobs {
		if src.done != nil {
			src.settle <- cancel
		}
	}
	for _, src := range jobs {
		if src.done != nil {
			b.mu.Unlock()
			<-src.done
			b.mu.Lock()
		}
		if it := src.item(s.items); it != nil {
			it.Streaming = false
			it.answer = nil
		}
	}
}

// Server-side history has no subscribers or live jobs. Compile each
// fenced source once before publishing the staged transcript.
func (b *Bridge) finishHistoryLocked(staging *sessionTranscript) {
	for _, src := range staging.answers {
		if src.stream != "" {
			source := src.String()
			b.mu.Unlock()
			delta, epoch := b.compileBatch(answerBatch{id: src.stream, source: source, finish: true})
			b.mu.Lock()
			if epoch == 0 {
				delta = answerDelta{Reset: true, TextDelta: literalAnswer(source)}
			}
			staging.items[src.index].applyAnswer(delta)
		}
		item := &staging.items[src.index]
		item.answer = nil
		if strings.Contains(item.Text, "mekugi:figure/") {
			text := item.Text
			b.mu.Unlock()
			imported := importFigureLinks(text)
			b.mu.Lock()
			staging.items[src.index].Text = imported
		}
	}
	staging.answers = nil
}

// prependPromptNotice prepends a text block to a session/prompt payload without
// mutating any caller-visible transcript copy.
func prependPromptNotice(forwardParams jsontext.Value, notice string) (jsontext.Value, bool) {
	if len(forwardParams) == 0 || forwardParams.Kind() != '{' || notice == "" {
		return nil, false
	}
	var payload map[string]jsontext.Value
	if json.Unmarshal(forwardParams, &payload) != nil {
		return nil, false
	}
	var prompt []jsontext.Value
	if rawPrompt, ok := payload["prompt"]; !ok || json.Unmarshal(rawPrompt, &prompt) != nil {
		return nil, false
	}
	block, err := json.Marshal(map[string]string{
		"type": "text",
		"text": notice,
	})
	if err != nil {
		return nil, false
	}
	updated := make([]jsontext.Value, 0, len(prompt)+1)
	updated = append(updated, jsontext.Value(block))
	updated = append(updated, prompt...)
	encodedPrompt, err := json.Marshal(updated)
	if err != nil {
		return nil, false
	}
	payload["prompt"] = jsontext.Value(encodedPrompt)
	out, err := json.Marshal(payload)
	if err != nil {
		return nil, false
	}
	return jsontext.Value(out), true
}
