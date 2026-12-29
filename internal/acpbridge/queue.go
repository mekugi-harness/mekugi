package acpbridge

import (
	"bytes"
	"crypto/rand"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strings"
	"time"
)

const maxQueuedMessages = 100

// An add echoes the queue twice (broadcast and reply), plus the added item.
// Reserve space for envelopes and IDs before accepting an upload.
const maxQueuedBytes = 5 << 20

// QueuedImage preserves an attached image for queued-message editing and replay.
type QueuedImage struct {
	Data     string `json:"data"`
	MimeType string `json:"mimeType"`
}

// QueuedTextAttachment preserves an attached text file/excerpt for editing.
type QueuedTextAttachment struct {
	Name   string  `json:"name"`
	Text   string  `json:"text"`
	Source *string `json:"source,omitempty"`
}

// QueuedMessage is a server-held follow-up prompt waiting for the active turn
// on an ACP session to finish, or to be edited/steered by any attached client.
type QueuedMessage struct {
	requestBytes    int
	ID              string                 `json:"id"`
	Text            string                 `json:"text,omitempty"`
	Images          []QueuedImage          `json:"images,omitempty"`
	TextAttachments []QueuedTextAttachment `json:"textAttachments,omitempty"`
	Prompt          []jsontext.Value       `json:"prompt"`
	CreatedAt       int64                  `json:"createdAt"`
}

func cloneQueuedMessage(in QueuedMessage) QueuedMessage {
	out := in
	if len(in.Images) > 0 {
		out.Images = append([]QueuedImage(nil), in.Images...)
	}
	if len(in.TextAttachments) > 0 {
		out.TextAttachments = make([]QueuedTextAttachment, len(in.TextAttachments))
		for i, att := range in.TextAttachments {
			copied := att
			if att.Source != nil {
				v := *att.Source
				copied.Source = &v
			}
			out.TextAttachments[i] = copied
		}
	}
	if len(in.Prompt) > 0 {
		out.Prompt = make([]jsontext.Value, len(in.Prompt))
		for i, block := range in.Prompt {
			out.Prompt[i] = bytes.Clone(block)
		}
	}
	return out
}

func (s *sessionState) cloneQueuedLocked() []QueuedMessage {
	if len(s.queued) == 0 {
		return nil
	}
	out := make([]QueuedMessage, len(s.queued))
	for i, item := range s.queued {
		out[i] = cloneQueuedMessage(item)
	}
	return out
}

func (s *sessionState) subscriberSliceLocked() []*wsClient {
	if len(s.subscribers) == 0 {
		return nil
	}
	out := make([]*wsClient, 0, len(s.subscribers))
	for c := range s.subscribers {
		out = append(out, c)
	}
	return out
}

func extractPlainTextBlock(raw jsontext.Value) (string, bool) {
	var obj map[string]jsontext.Value
	if err := json.Unmarshal(raw, &obj); err != nil || len(obj) != 2 {
		return "", false
	}
	var typ, text string
	if json.Unmarshal(obj["type"], &typ) != nil || typ != "text" {
		return "", false
	}
	if json.Unmarshal(obj["text"], &text) != nil {
		return "", false
	}
	return text, true
}

func encodePlainTextBlock(text string) (jsontext.Value, error) {
	raw, err := json.Marshal(&struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}{
		Type: "text",
		Text: text,
	}, json.Deterministic(true))
	if err != nil {
		return nil, err
	}
	return jsontext.Value(raw), nil
}

// coalesceQueuedMessages merges all queued follow-up prompts into a single
// prompt, matching Mekugi's native queue flush behavior on turn completion.
func coalesceQueuedMessages(items []QueuedMessage) QueuedMessage {
	if len(items) == 1 {
		return cloneQueuedMessage(items[0])
	}
	out := QueuedMessage{
		ID:        items[0].ID,
		CreatedAt: items[0].CreatedAt,
	}
	var textParts []string
	for _, item := range items {
		cloned := cloneQueuedMessage(item)
		if cloned.Text != "" {
			textParts = append(textParts, cloned.Text)
		}
		if len(cloned.Images) > 0 {
			out.Images = append(out.Images, cloned.Images...)
		}
		if len(cloned.TextAttachments) > 0 {
			out.TextAttachments = append(out.TextAttachments, cloned.TextAttachments...)
		}
		for _, block := range cloned.Prompt {
			if len(out.Prompt) > 0 {
				if prevText, ok := extractPlainTextBlock(out.Prompt[len(out.Prompt)-1]); ok {
					if nextText, ok := extractPlainTextBlock(block); ok {
						if merged, err := encodePlainTextBlock(prevText + "\n" + nextText); err == nil {
							out.Prompt[len(out.Prompt)-1] = merged
							continue
						}
					}
				}
			}
			out.Prompt = append(out.Prompt, block)
		}
	}
	out.Text = strings.Join(textParts, "\n")
	return out
}

func buildQueuedPromptForwardParams(sessionID string, prompt []jsontext.Value) (jsontext.Value, error) {
	payload := struct {
		SessionID string           `json:"sessionId"`
		Prompt    []jsontext.Value `json:"prompt"`
	}{
		SessionID: sessionID,
		Prompt:    prompt,
	}
	raw, err := json.Marshal(&payload, json.Deterministic(true))
	if err != nil {
		return nil, err
	}
	return jsontext.Value(raw), nil
}

func encodeNotification(method string, params any) (jsontext.Value, jsontext.Value) {
	raw, err := json.Marshal(params, json.Deterministic(true))
	if err != nil {
		return nil, nil
	}
	wire, err := json.Marshal(&rpcMessage{JSONRPC: "2.0", Method: method, Params: raw})
	if err != nil {
		return nil, nil
	}
	return raw, wire
}

func (b *Bridge) sendNotificationToClients(clients []*wsClient, method string, params any) {
	if len(clients) == 0 {
		return
	}
	_, wireMsg := encodeNotification(method, params)
	if wireMsg == nil {
		return
	}
	for _, c := range clients {
		c.trySend(wireMsg)
	}
}

func (b *Bridge) broadcastQueueChanged(clients []*wsClient, key sessionKey, queued []QueuedMessage) {
	if queued == nil {
		queued = []QueuedMessage{}
	}
	b.sendNotificationToClients(clients, "bridge/session/queue/changed", &struct {
		AgentID   string          `json:"agentId"`
		SessionID string          `json:"sessionId"`
		Queued    []QueuedMessage `json:"queued"`
	}{
		AgentID:   key.agentID,
		SessionID: key.sessionID,
		Queued:    queued,
	})
}

func (b *Bridge) broadcastPromptStarted(clients []*wsClient, key sessionKey, item QueuedMessage) {
	b.sendNotificationToClients(clients, "bridge/session/prompt/started", &struct {
		AgentID         string                 `json:"agentId"`
		SessionID       string                 `json:"sessionId"`
		Text            string                 `json:"text,omitempty"`
		Images          []QueuedImage          `json:"images,omitempty"`
		TextAttachments []QueuedTextAttachment `json:"textAttachments,omitempty"`
	}{
		AgentID:         key.agentID,
		SessionID:       key.sessionID,
		Text:            item.Text,
		Images:          item.Images,
		TextAttachments: item.TextAttachments,
	})
}

func (b *Bridge) broadcastTurnEnded(clients []*wsClient, key sessionKey, result jsontext.Value, errText, followUpSource string) {
	b.sendNotificationToClients(clients, "bridge/session/turn/ended", &struct {
		AgentID        string         `json:"agentId"`
		SessionID      string         `json:"sessionId"`
		Result         jsontext.Value `json:"result,omitzero"`
		FollowUpSource string         `json:"followUpSource,omitempty"`
		Error          string         `json:"error,omitempty"`
	}{
		AgentID:        key.agentID,
		SessionID:      key.sessionID,
		Result:         result,
		FollowUpSource: followUpSource,
		Error:          errText,
	})
}

func (b *Bridge) finishPromptAndMaybeDrain(
	agent *agentProcess,
	proc *runningProc,
	key sessionKey,
	turnGen uint64,
	reply rpcMessage,
	callErr error,
) {
	var (
		cwd         string
		nextForward jsontext.Value
		nextGen     uint64
		hasNext     bool
		stale       bool
	)

	var errText string
	if callErr != nil {
		errText = callErr.Error()
	} else if reply.Error != nil {
		errText = reply.Error.Message
	}

	// The agent can acknowledge cancellation before the notification
	// handler reacquires the session lock.
	var result struct {
		StopReason string `json:"stopReason"`
	}
	cancelled := json.Unmarshal(reply.Result, &result) == nil && result.StopReason == "cancelled"

	if agent.cfg.Kind == "agy" {
		b.mu.Lock()
		lastHookStep := 0
		if sess, ok := b.sessions[key]; ok {
			lastHookStep = sess.lastHookStep
		}
		b.mu.Unlock()
		b.syncLiveAgyHooks(agent.cfg, key, lastHookStep, 0)
	}
	extMod, hasExtMod := adapterForKind(agent.cfg.Kind).ExternalModTime(agent.cfg, key.sessionID)

	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		if hasExtMod {
			sess.externalModTime = extMod
		}
		if sess.turnGen == turnGen && sess.activePrompts == 1 {
			b.finishAnswersLocked(sess, cancelled || errText != "")
		}
		if sess.turnGen != turnGen {
			stale = true
		} else {
			if sess.activePrompts > 0 {
				sess.activePrompts--
			}
			cwd = sess.cwd
			subs := sess.subscriberSliceLocked()
			if sess.activePrompts == 0 {
				if !cancelled && !sess.turnCancelled && callErr == nil && reply.Error == nil && len(sess.queued) > 0 {
					coalesced := coalesceQueuedMessages(sess.queued)
					if fwd, err := buildQueuedPromptForwardParams(key.sessionID, coalesced.Prompt); err == nil {
						sess.queued = nil
						sess.activePrompts = 1
						sess.activeTurn = true
						sess.turnStartedAt = time.Now()
						sess.turnCancelled = false
						sess.lastTurnEndedAt = time.Time{}
						sess.bufferedUpdates = nil
						sess.recordUserPromptLocked(fwd)
						nextForward = fwd
						nextGen = sess.turnGen
						hasNext = true
						// Enqueue notifications under b.mu so wire order matches state transitions.
						b.broadcastQueueChanged(subs, key, sess.cloneQueuedLocked())
						b.broadcastPromptStarted(subs, key, coalesced)
					}
				}
				if !hasNext {
					sess.activeTurn = false
					sess.turnStartedAt = time.Time{}
					sess.recordedPromptPending = false
					sess.lastTurnEndedAt = time.Now()
					if errText == "" && result.StopReason == "end_turn" && lastReply(sess.items) != "" {
						sess.followUpSource = rand.Text()
					}
					b.broadcastTurnEnded(subs, key, reply.Result, errText, sess.followUpSource)
				}
			}
		}
	}
	b.mu.Unlock()

	if stale {
		return
	}
	if cwd == "" {
		cwd = agent.cfg.DefaultCwd
	}
	b.scheduleRuntimeRefresh(agent.cfg, key.sessionID, cwd)
	agent.refreshQuotaAsync()

	if hasNext {
		b.runServerPrompt(agent, proc, key, nextGen, nextForward)
	}
}

func (b *Bridge) runServerPrompt(agent *agentProcess, proc *runningProc, key sessionKey, turnGen uint64, forwardParams jsontext.Value) {
	b.turnWG.Add(1)
	go func() {
		defer b.turnWG.Done()
		activeProc := proc
		if activeProc == nil {
			var err error
			activeProc, err = agent.ensureProcess(b.ctx, true)
			if err != nil {
				b.finishPromptAndMaybeDrain(agent, nil, key, turnGen, rpcMessage{}, err)
				return
			}
		}
		reply, err := activeProc.call(activeProc.ctx, "session/prompt", forwardParams)
		b.finishPromptAndMaybeDrain(agent, activeProc, key, turnGen, reply, err)
	}()
}

func (b *Bridge) handleSessionQueueAdd(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID         string                 `json:"agentId"`
		SessionID       string                 `json:"sessionId"`
		Text            string                 `json:"text,omitempty"`
		Images          []QueuedImage          `json:"images,omitempty"`
		TextAttachments []QueuedTextAttachment `json:"textAttachments,omitempty"`
		Prompt          []jsontext.Value       `json:"prompt"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" || len(params.Prompt) == 0 {
		b.sendError(client, msg.ID, -32602, "agentId, sessionId, and non-empty prompt are required")
		return
	}
	agent, ok := b.agents[params.AgentID]
	if !ok {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
		return
	}

	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}
	item := QueuedMessage{
		requestBytes:    len(msg.Params),
		Text:            params.Text,
		Images:          params.Images,
		TextAttachments: params.TextAttachments,
		Prompt:          params.Prompt,
		CreatedAt:       time.Now().UnixMilli(),
	}

	var (
		startNow    bool
		forward     jsontext.Value
		turnGen     uint64
		subs        []*wsClient
		queuedAfter []QueuedMessage
		managedSnap []managedSessionRecord
		usageUpdate *sessionUsage
		usageSubs   []*wsClient
	)

	b.mu.Lock()
	if err := b.waitForSessionLoadLocked(client.ctx, key); err != nil {
		b.mu.Unlock()
		if client.ctx.Err() == nil {
			b.sendError(client, msg.ID, -32000, err.Error())
		}
		return
	}
	sess := b.getOrCreateSessionLocked(key)
	sess.subscribers[client] = struct{}{}
	if !sess.activeTurn && len(sess.queued) == 0 {
		fwd, err := buildQueuedPromptForwardParams(params.SessionID, item.Prompt)
		if err != nil {
			b.mu.Unlock()
			b.sendError(client, msg.ID, -32603, "failed to encode prompt params")
			return
		}
		_, managedSnap, usageUpdate, usageSubs = b.promoteSessionManagedLocked(key, sess, agent.cfg)
		sess.activePrompts++
		sess.activeTurn = true
		sess.turnStartedAt = time.Now()
		sess.turnCancelled = false
		sess.lastTurnEndedAt = time.Time{}
		sess.bufferedUpdates = nil
		turnGen = sess.turnGen
		sess.recordUserPromptLocked(fwd)
		startNow = true
		forward = fwd
		subs = sess.subscriberSliceLocked()
		queuedAfter = sess.cloneQueuedLocked()
		b.broadcastPromptStarted(subs, key, item)
	} else {
		if len(sess.queued) >= maxQueuedMessages {
			b.mu.Unlock()
			b.sendError(client, msg.ID, -32602, "queued message limit reached")
			return
		}
		total := item.requestBytes
		for _, existing := range sess.queued {
			total += existing.requestBytes
		}
		if total > maxQueuedBytes {
			b.mu.Unlock()
			b.sendError(client, msg.ID, -32602, "ACP queue exceeds 5 MiB encoded. Send after the active turn finishes.")
			return
		}
		sess.nextQueueSeq++
		item.ID = fmt.Sprintf("q-%d", sess.nextQueueSeq)
		sess.queued = append(sess.queued, cloneQueuedMessage(item))
		subs = sess.subscriberSliceLocked()
		queuedAfter = sess.cloneQueuedLocked()
		b.broadcastQueueChanged(subs, key, queuedAfter)
	}
	b.mu.Unlock()

	if startNow {
		b.persistManagedSessions(managedSnap)
		if usageUpdate != nil {
			b.broadcastUsageUpdate(usageSubs, key, *usageUpdate)
		}
		b.runServerPrompt(agent, nil, key, turnGen, forward)
		if len(msg.ID) > 0 {
			b.sendResult(client, msg.ID, &struct {
				Started bool            `json:"started"`
				Queued  []QueuedMessage `json:"queued"`
			}{
				Started: true,
				Queued:  nonNilQueued(queuedAfter),
			})
		}
		return
	}

	if len(msg.ID) > 0 {
		b.sendResult(client, msg.ID, &struct {
			Item   QueuedMessage   `json:"item"`
			Queued []QueuedMessage `json:"queued"`
		}{
			Item:   item,
			Queued: nonNilQueued(queuedAfter),
		})
	}
}

func (b *Bridge) handleSessionQueueTake(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		ID        string `json:"id"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" || params.ID == "" {
		b.sendError(client, msg.ID, -32602, "agentId, sessionId, and id are required")
		return
	}
	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}

	var (
		taken       QueuedMessage
		found       bool
		subs        []*wsClient
		queuedAfter []QueuedMessage
	)
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		for i, item := range sess.queued {
			if item.ID == params.ID {
				taken = cloneQueuedMessage(item)
				sess.queued = append(sess.queued[:i], sess.queued[i+1:]...)
				found = true
				subs = sess.subscriberSliceLocked()
				queuedAfter = sess.cloneQueuedLocked()
				break
			}
		}
	}
	b.mu.Unlock()

	if !found {
		b.sendError(client, msg.ID, -32000, "This message has already left the queue.")
		return
	}
	b.broadcastQueueChanged(subs, key, queuedAfter)
	if len(msg.ID) > 0 {
		b.sendResult(client, msg.ID, &struct {
			Item   QueuedMessage   `json:"item"`
			Queued []QueuedMessage `json:"queued"`
		}{
			Item:   taken,
			Queued: nonNilQueued(queuedAfter),
		})
	}
}

func (b *Bridge) handleSessionQueueSteer(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		ID        string `json:"id"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" || params.ID == "" {
		b.sendError(client, msg.ID, -32602, "agentId, sessionId, and id are required")
		return
	}
	agent, ok := b.agents[params.AgentID]
	if !ok {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
		return
	}
	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}

	var (
		found       bool
		forward     jsontext.Value
		turnGen     uint64
		queuedAfter []QueuedMessage
	)
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		sess.subscribers[client] = struct{}{}
		for i, item := range sess.queued {
			if item.ID == params.ID {
				fwd, err := buildQueuedPromptForwardParams(params.SessionID, item.Prompt)
				if err != nil {
					b.mu.Unlock()
					b.sendError(client, msg.ID, -32603, "failed to encode prompt params")
					return
				}
				taken := cloneQueuedMessage(item)
				sess.queued = append(sess.queued[:i], sess.queued[i+1:]...)
				sess.activePrompts++
				sess.activeTurn = true
				sess.turnCancelled = false
				sess.lastTurnEndedAt = time.Time{}
				if sess.activePrompts == 1 {
					sess.turnStartedAt = time.Now()
					sess.bufferedUpdates = nil
				}
				turnGen = sess.turnGen
				sess.recordUserPromptLocked(fwd)
				found = true
				forward = fwd
				subs := sess.subscriberSliceLocked()
				queuedAfter = sess.cloneQueuedLocked()
				b.broadcastQueueChanged(subs, key, queuedAfter)
				b.broadcastPromptStarted(subs, key, taken)
				break
			}
		}
	}
	b.mu.Unlock()

	if !found {
		b.sendError(client, msg.ID, -32000, "This message has already left the queue.")
		return
	}
	b.runServerPrompt(agent, nil, key, turnGen, forward)
	if len(msg.ID) > 0 {
		b.sendResult(client, msg.ID, &struct {
			Steered bool            `json:"steered"`
			Queued  []QueuedMessage `json:"queued"`
		}{
			Steered: true,
			Queued:  nonNilQueued(queuedAfter),
		})
	}
}

func (b *Bridge) handleSessionQueueDelete(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		ID        string `json:"id"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" || params.ID == "" {
		b.sendError(client, msg.ID, -32602, "agentId, sessionId, and id are required")
		return
	}
	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}

	var (
		changed     bool
		subs        []*wsClient
		queuedAfter []QueuedMessage
	)
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		for i, item := range sess.queued {
			if item.ID == params.ID {
				sess.queued = append(sess.queued[:i], sess.queued[i+1:]...)
				changed = true
				subs = sess.subscriberSliceLocked()
				queuedAfter = sess.cloneQueuedLocked()
				break
			}
		}
	}
	b.mu.Unlock()

	if changed {
		b.broadcastQueueChanged(subs, key, queuedAfter)
	}
	if len(msg.ID) > 0 {
		b.sendResult(client, msg.ID, &struct {
			Queued []QueuedMessage `json:"queued"`
		}{
			Queued: nonNilQueued(queuedAfter),
		})
	}
}

func nonNilQueued(in []QueuedMessage) []QueuedMessage {
	if in == nil {
		return []QueuedMessage{}
	}
	return in
}
