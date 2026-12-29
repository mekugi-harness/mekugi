package acpbridge

import (
	"cmp"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

const (
	wakeupsFileName          = "wakeups.json"
	sessionOverridesFileName = "session-cwds.json"
	maxPersistedWakeups      = 1024
	maxPersistedOverrides    = 2048
)

// SessionWakeup is a durable one-shot alarm scheduled by an ACP session via
// the schedule_wakeup MCP tool.
type SessionWakeup struct {
	ID        string `json:"id"`
	AgentID   string `json:"agentId"`
	SessionID string `json:"sessionId"`
	DueAtMs   int64  `json:"dueAtMs"`
	Reason    string `json:"reason,omitempty"`
}

type wakeupsFile struct {
	Version int             `json:"version"`
	Wakeups []SessionWakeup `json:"wakeups"`
}

// Keep the existing session-cwds.json format readable across upgrades.
type sessionOverride struct {
	Cwd   string `json:"cwd,omitempty"`
	Title string `json:"title,omitempty"`
}

type sessionOverrideRecord struct {
	AgentID   string `json:"agentId"`
	SessionID string `json:"sessionId"`
	sessionOverride
}

type sessionOverridesFile struct {
	Version  int                     `json:"version"`
	Sessions []sessionOverrideRecord `json:"sessions"`
}

func (b *Bridge) loadWakeupsAndOverrides() {
	if b.stateDir == "" {
		return
	}
	if data, err := os.ReadFile(filepath.Join(b.stateDir, wakeupsFileName)); err == nil {
		var parsed wakeupsFile
		if json.Unmarshal(data, &parsed) == nil {
			for _, w := range parsed.Wakeups {
				w.ID = strings.TrimSpace(w.ID)
				w.AgentID = strings.TrimSpace(w.AgentID)
				w.SessionID = strings.TrimSpace(w.SessionID)
				if w.ID == "" || w.AgentID == "" || w.SessionID == "" || w.DueAtMs <= 0 {
					continue
				}
				key := sessionKey{agentID: w.AgentID, sessionID: w.SessionID}
				b.wakeups[key] = append(b.wakeups[key], w)
			}
		}
	}
	if data, err := os.ReadFile(filepath.Join(b.stateDir, sessionOverridesFileName)); err == nil {
		var parsed sessionOverridesFile
		if json.Unmarshal(data, &parsed) == nil {
			for _, rec := range parsed.Sessions {
				aid := strings.TrimSpace(rec.AgentID)
				sid := strings.TrimSpace(rec.SessionID)
				if aid == "" || sid == "" {
					continue
				}
				if filepath.IsAbs(rec.Cwd) {
					rec.Cwd = filepath.Clean(rec.Cwd)
				} else {
					rec.Cwd = ""
				}
				rec.Title = strings.TrimSpace(rec.Title)
				if rec.Cwd != "" || rec.Title != "" {
					b.sessionOverrides[sessionKey{agentID: aid, sessionID: sid}] = rec.sessionOverride
				}
			}
		}
	}
}

func (b *Bridge) signalWakeupRunner() {
	select {
	case b.wakeupNotify <- struct{}{}:
	default:
	}
}

func (b *Bridge) snapshotWakeupsLocked() []SessionWakeup {
	var all []SessionWakeup
	for _, list := range b.wakeups {
		all = append(all, list...)
	}
	sort.Slice(all, func(i, j int) bool {
		if all[i].DueAtMs != all[j].DueAtMs {
			return all[i].DueAtMs < all[j].DueAtMs
		}
		if all[i].AgentID != all[j].AgentID {
			return all[i].AgentID < all[j].AgentID
		}
		if all[i].SessionID != all[j].SessionID {
			return all[i].SessionID < all[j].SessionID
		}
		return all[i].ID < all[j].ID
	})
	if len(all) > maxPersistedWakeups {
		all = all[:maxPersistedWakeups]
	}
	return all
}

// nextWakeupsMapLocked returns the earliest scheduled wake-up timestamp (Unix
// seconds) per "agentId:sessionId" key, matching native thread/wakeups/changed.
func (b *Bridge) nextWakeupsMapLocked() map[string]int64 {
	out := make(map[string]int64, len(b.wakeups))
	for key, list := range b.wakeups {
		if len(list) == 0 {
			continue
		}
		earliest := list[0].DueAtMs
		for _, w := range list[1:] {
			if w.DueAtMs < earliest {
				earliest = w.DueAtMs
			}
		}
		out[key.agentID+":"+key.sessionID] = earliest / 1000
	}
	return out
}

func (b *Bridge) persistWakeups(snapshot []SessionWakeup) {
	b.persistStateFile(wakeupsFileName, &wakeupsFile{Version: 1, Wakeups: snapshot})
}

func (b *Bridge) snapshotSessionOverridesLocked() []sessionOverrideRecord {
	records := make([]sessionOverrideRecord, 0, len(b.sessionOverrides))
	for key, saved := range b.sessionOverrides {
		records = append(records, sessionOverrideRecord{
			AgentID:         key.agentID,
			SessionID:       key.sessionID,
			sessionOverride: saved,
		})
	}
	sort.Slice(records, func(i, j int) bool {
		// Title-only entries must not evict a wake-up's working directory.
		if (records[i].Cwd == "") != (records[j].Cwd == "") {
			return records[i].Cwd != ""
		}
		if records[i].AgentID != records[j].AgentID {
			return records[i].AgentID < records[j].AgentID
		}
		return records[i].SessionID < records[j].SessionID
	})
	if len(records) > maxPersistedOverrides {
		records = records[:maxPersistedOverrides]
	}
	return records
}

func (b *Bridge) persistSessionOverrides(snapshot []sessionOverrideRecord) {
	b.persistStateFile(sessionOverridesFileName, &sessionOverridesFile{Version: 1, Sessions: snapshot})
}

func (b *Bridge) broadcastWakeupsChanged(nextAt map[string]int64) {
	if nextAt == nil {
		nextAt = map[string]int64{}
	}
	b.broadcast("bridge/wakeups/changed", &struct {
		NextAt map[string]int64 `json:"nextAt"`
	}{
		NextAt: nextAt,
	})
}

func (b *Bridge) broadcastSessionCwdChanged(key sessionKey, cwd string) {
	b.broadcast("bridge/session/cwd/changed", &struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		Cwd       string `json:"cwd"`
	}{
		AgentID:   key.agentID,
		SessionID: key.sessionID,
		Cwd:       cwd,
	})
}

func (b *Bridge) recordSessionWakeup(key sessionKey, alarm SessionWakeup) {
	alarm.AgentID = key.agentID
	alarm.SessionID = key.sessionID
	if alarm.ID == "" || alarm.DueAtMs <= 0 {
		return
	}
	b.mu.Lock()
	list := b.wakeups[key]
	replaced := false
	for i := range list {
		if list[i].ID == alarm.ID {
			list[i] = alarm
			replaced = true
			break
		}
	}
	if !replaced {
		list = append(list, alarm)
	}
	b.wakeups[key] = list
	snap := b.snapshotWakeupsLocked()
	nextAt := b.nextWakeupsMapLocked()
	b.mu.Unlock()

	b.persistWakeups(snap)
	b.signalWakeupRunner()
	b.broadcastWakeupsChanged(nextAt)
}

func (b *Bridge) recordSessionCwd(key sessionKey, cwd string) {
	cleaned := filepath.Clean(cwd)
	if !filepath.IsAbs(cleaned) {
		return
	}
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		sess.cwd = cleaned
	}
	saved := b.sessionOverrides[key]
	saved.Cwd = cleaned
	b.sessionOverrides[key] = saved
	snap := b.snapshotSessionOverridesLocked()
	b.mu.Unlock()

	b.persistSessionOverrides(snap)
	b.broadcastSessionCwdChanged(key, cleaned)
}

func (b *Bridge) clearSessionWakeupsLocked(key sessionKey) (changed bool, snap []SessionWakeup, nextAt map[string]int64) {
	if _, ok := b.wakeups[key]; !ok {
		return false, nil, nil
	}
	delete(b.wakeups, key)
	return true, b.snapshotWakeupsLocked(), b.nextWakeupsMapLocked()
}

func (b *Bridge) clearSessionCwdLocked(key sessionKey) (changed bool, snap []sessionOverrideRecord) {
	saved := b.sessionOverrides[key]
	if saved.Cwd == "" {
		return false, nil
	}
	if saved.Title == "" {
		delete(b.sessionOverrides, key)
	} else {
		saved.Cwd = ""
		b.sessionOverrides[key] = saved
	}
	return true, b.snapshotSessionOverridesLocked()
}

func (b *Bridge) runWakeupRunner() {
	for {
		b.mu.Lock()
		var (
			hasNext  bool
			earliest int64
			dueAlarm *SessionWakeup
			dueKey   sessionKey
			dueIdx   int
		)
		nowMs := time.Now().UnixMilli()
		for key, list := range b.wakeups {
			for i, w := range list {
				if !hasNext || w.DueAtMs < earliest {
					hasNext = true
					earliest = w.DueAtMs
				}
				if w.DueAtMs <= nowMs && (dueAlarm == nil || w.DueAtMs < dueAlarm.DueAtMs) {
					cp := w
					dueAlarm = &cp
					dueKey = key
					dueIdx = i
				}
			}
		}

		if dueAlarm != nil {
			sess := b.sessions[dueKey]
			busy := sess != nil && (sess.activeTurn || sess.loading || len(sess.queued) > 0)
			if busy {
				// Defer busy sessions by 5 seconds, matching core wakeups.rs.
				b.wakeups[dueKey][dueIdx].DueAtMs = nowMs + 5_000
				b.mu.Unlock()
				select {
				case <-b.ctx.Done():
					return
				case <-b.wakeupNotify:
				case <-time.After(5 * time.Second):
				}
				continue
			}
			// Claim and remove the due wake-up.
			list := b.wakeups[dueKey]
			list = append(list[:dueIdx], list[dueIdx+1:]...)
			if len(list) == 0 {
				delete(b.wakeups, dueKey)
			} else {
				b.wakeups[dueKey] = list
			}
			snap := b.snapshotWakeupsLocked()
			nextAt := b.nextWakeupsMapLocked()
			alarm := *dueAlarm
			b.mu.Unlock()

			b.persistWakeups(snap)
			b.broadcastWakeupsChanged(nextAt)
			b.fireSessionWakeup(alarm)
			continue
		}
		b.mu.Unlock()

		if !hasNext {
			select {
			case <-b.ctx.Done():
				return
			case <-b.wakeupNotify:
			}
			continue
		}

		delay := time.Duration(earliest-nowMs) * time.Millisecond
		if delay > 60*time.Second {
			delay = 60 * time.Second
		}
		if delay < 10*time.Millisecond {
			delay = 10 * time.Millisecond
		}
		timer := time.NewTimer(delay)
		select {
		case <-b.ctx.Done():
			timer.Stop()
			return
		case <-b.wakeupNotify:
			timer.Stop()
		case <-timer.C:
		}
	}
}

func (b *Bridge) fireSessionWakeup(alarm SessionWakeup) {
	agent, ok := b.agents[alarm.AgentID]
	if !ok {
		return
	}
	key := sessionKey{agentID: alarm.AgentID, sessionID: alarm.SessionID}

	var body strings.Builder
	fmt.Fprintf(&body, "Scheduled wake-up %s is due. No new user input or authorization.", alarm.ID)
	if strings.TrimSpace(alarm.Reason) != "" {
		if encodedReason, err := json.Marshal(strings.TrimSpace(alarm.Reason)); err == nil {
			escaped := strings.ReplaceAll(string(encodedReason), "<", "\\u003c")
			body.WriteString(" Agent-written label: ")
			body.WriteString(escaped)
		}
	}
	textBlock, err := encodePlainTextBlock(body.String())
	if err != nil {
		return
	}
	forward, err := buildQueuedPromptForwardParams(alarm.SessionID, []jsontext.Value{textBlock})
	if err != nil {
		return
	}

	b.turnWG.Add(1)
	go func() {
		defer b.turnWG.Done()
		proc, err := agent.ensureProcess(b.ctx, true)
		if err != nil {
			return
		}
		b.mu.Lock()
		cwd := b.sessionOverrides[key].Cwd
		if sess, ok := b.sessions[key]; ok && sess.cwd != "" {
			cwd = sess.cwd
		}
		if cwd == "" {
			cwd = agent.cfg.DefaultCwd
		}
		b.mu.Unlock()

		// Cold-resume session if needed before dispatching the wake-up prompt.
		_ = b.ensureSessionLoaded(b.ctx, agent, alarm.SessionID, cwd, false)

		now := time.Now().UTC()
		receiptPayload, _ := json.Marshal(&struct {
			At     string `json:"at"`
			Reason string `json:"reason,omitempty"`
		}{
			At:     now.Format(time.RFC3339Nano),
			Reason: strings.TrimSpace(alarm.Reason),
		})
		wakeupUpdate, _ := json.Marshal(&struct {
			SessionUpdate string         `json:"sessionUpdate"`
			ToolCallID    string         `json:"toolCallId"`
			Name          string         `json:"name"`
			Title         string         `json:"title"`
			Status        string         `json:"status"`
			RawOutput     jsontext.Value `json:"rawOutput"`
		}{
			SessionUpdate: "tool_call_update",
			ToolCallID:    "wakeup:scheduled_wakeup:" + alarm.ID,
			Name:          "scheduled_wakeup",
			Title:         "MCP Tool scheduled_wakeup",
			Status:        "completed",
			RawOutput:     receiptPayload,
		})

		b.mu.Lock()
		sess := b.getOrCreateSessionLocked(key)
		if sess.activeTurn || len(sess.queued) > 0 {
			// Session became busy while loading; re-queue alarm for 5s later.
			alarm.DueAtMs = time.Now().UnixMilli() + 5_000
			b.wakeups[key] = append(b.wakeups[key], alarm)
			snap := b.snapshotWakeupsLocked()
			nextAt := b.nextWakeupsMapLocked()
			b.mu.Unlock()
			b.persistWakeups(snap)
			b.signalWakeupRunner()
			b.broadcastWakeupsChanged(nextAt)
			return
		}
		_, managedSnap, usageUpdate, usageSubs := b.promoteSessionManagedLocked(key, sess, agent.cfg)
		sess.activePrompts++
		sess.activeTurn = true
		sess.turnCancelled = false
		sess.lastActivityAt = now
		sess.lastTurnEndedAt = time.Time{}
		sess.turnStartedAt = now
		sess.bufferedUpdates = nil
		turnGen := sess.turnGen
		_, _ = sess.applyUpdateLocked(wakeupUpdate, agent.cfg, false)
		subs := sess.subscriberSliceLocked()
		b.mu.Unlock()

		b.persistManagedSessions(managedSnap)
		if usageUpdate != nil {
			b.broadcastUsageUpdate(usageSubs, key, *usageUpdate)
		}
		if len(subs) > 0 {
			b.sendNotificationToClients(subs, "session/update", &struct {
				AgentID   string         `json:"agentId"`
				SessionID string         `json:"sessionId"`
				Update    jsontext.Value `json:"update"`
			}{
				AgentID:   key.agentID,
				SessionID: key.sessionID,
				Update:    wakeupUpdate,
			})
		}

		b.runServerPrompt(agent, proc, key, turnGen, forward)
	}()
}

// Keep provider fields intact while applying bridge-owned session state.
func (b *Bridge) overlaySessionList(agentID string, raw jsontext.Value) jsontext.Value {
	var envelope map[string]jsontext.Value
	if json.Unmarshal(raw, &envelope) != nil {
		return raw
	}
	var sessions []map[string]jsontext.Value
	if json.Unmarshal(envelope["sessions"], &sessions) != nil || len(sessions) == 0 {
		return raw
	}
	changed := false
	var managedChanged bool
	b.mu.Lock()
	agent := b.agents[agentID]
	for i := range sessions {
		var sid string
		if json.Unmarshal(sessions[i]["sessionId"], &sid) != nil || sid == "" {
			continue
		}
		key := sessionKey{agentID: agentID, sessionID: sid}
		sess := b.sessions[key]
		active := sess != nil && sess.activeTurn
		draft := agent != nil && agent.cfg.Kind == "gemini" && strings.HasPrefix(sid, "gemini-draft:")
		var meta map[string]jsontext.Value
		if rawMeta := sessions[i]["_meta"]; (active || draft) && len(rawMeta) != 0 {
			_ = json.Unmarshal(rawMeta, &meta)
		}
		if draft {
			var cid string
			if json.Unmarshal(meta["remoteCid"], &cid) == nil && strings.HasPrefix(cid, "c_") {
				alias := sessionKey{agentID: agentID, sessionID: cid}
				if ts, exists := b.managedSessions[alias]; exists {
					b.managedSessions[key] = max(ts, b.managedSessions[key])
					delete(b.managedSessions, alias)
					managedChanged = true
				}
			}
		}
		if active {
			if meta == nil {
				meta = make(map[string]jsontext.Value)
			}
			meta["running"] = jsontext.Value("true")
			if encoded, err := json.Marshal(meta); err == nil {
				sessions[i]["_meta"] = encoded
				changed = true
			}
		}
		if title := b.sessionOverrides[key].Title; title != "" {
			if encoded, err := json.Marshal(title); err == nil {
				sessions[i]["title"] = encoded
				changed = true
			}
		}
		if cwd := b.sessionOverrides[key].Cwd; cwd != "" {
			if encoded, err := json.Marshal(cwd); err == nil {
				sessions[i]["cwd"] = encoded
				changed = true
			}
		}
	}
	var managed []managedSessionRecord
	if managedChanged {
		managed = b.snapshotManagedSessionsLocked()
	}
	b.mu.Unlock()
	b.persistManagedSessions(managed)
	if !changed {
		return raw
	}
	if encodedSessions, err := json.Marshal(sessions); err == nil {
		envelope["sessions"] = encodedSessions
		if reEncoded, err := json.Marshal(envelope, json.Deterministic(true)); err == nil {
			return reEncoded
		}
	}
	return raw
}

// extractMcpToolCall parses canonical MCP tool name and arguments from a
// sessionItem across both wrapped call_mcp_tool and direct MCP call shapes.
func extractMcpToolCall(item *sessionItem) (string, jsontext.Value) {
	title := strings.TrimSpace(cmp.Or(item.Title, item.Name))
	normalizeName := func(raw string) string {
		s := strings.TrimSpace(raw)
		if strings.HasPrefix(strings.ToLower(s), "mcp tool ") {
			s = strings.TrimSpace(s[len("mcp tool "):])
		}
		if idx := strings.LastIndex(s, "__"); idx >= 0 {
			s = s[idx+2:]
		}
		if idx := strings.LastIndex(s, ":"); idx >= 0 {
			s = s[idx+1:]
		}
		if idx := strings.LastIndex(s, "."); idx >= 0 {
			s = s[idx+1:]
		}
		return strings.ToLower(strings.TrimSpace(s))
	}
	fromTitle := normalizeName(title)
	if len(item.RawInput) == 0 || item.RawInput.Kind() != '{' {
		return fromTitle, nil
	}
	var envelope struct {
		ToolName  string         `json:"toolName,case:ignore"`
		Tool      string         `json:"tool"`
		Arguments jsontext.Value `json:"arguments,case:ignore"`
		Args      jsontext.Value `json:"args"`
	}
	if json.Unmarshal(item.RawInput, &envelope) == nil {
		innerName := normalizeName(cmp.Or(envelope.ToolName, envelope.Tool))
		innerArgs := envelope.Arguments
		if len(innerArgs) == 0 {
			innerArgs = envelope.Args
		}
		if innerName != "" {
			return innerName, innerArgs
		}
		if len(innerArgs) > 0 && innerArgs.Kind() == '{' {
			return fromTitle, innerArgs
		}
	}
	return fromTitle, item.RawInput
}

func extractScheduledWakeupEffect(item *sessionItem, args jsontext.Value) *SessionWakeup {
	outText := strings.TrimSpace(extractToolOutputText(item.RawOutput, item.Content))
	if outText == "" {
		return nil
	}
	var out struct {
		ID string `json:"id"`
		At string `json:"at"`
	}
	if json.Unmarshal([]byte(outText), &out) != nil || strings.TrimSpace(out.At) == "" {
		return nil
	}
	parsedAt, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(out.At))
	if err != nil {
		parsedAt, err = time.Parse(time.RFC3339, strings.TrimSpace(out.At))
		if err != nil {
			return nil
		}
	}
	dueMs := parsedAt.UnixMilli()
	if dueMs <= time.Now().UnixMilli() {
		return nil
	}
	var inputArgs struct {
		Reason string `json:"reason"`
	}
	if len(args) > 0 {
		_ = json.Unmarshal(args, &inputArgs)
	}
	id := strings.TrimSpace(out.ID)
	if id == "" {
		id = item.ToolCallID
	}
	return &SessionWakeup{
		ID:      id,
		DueAtMs: dueMs,
		Reason:  strings.TrimSpace(inputArgs.Reason),
	}
}

func extractSwitchProjectCwdEffect(item *sessionItem) string {
	name, args := extractMcpToolCall(item)
	if name != "switch_project" {
		return ""
	}
	outText := strings.TrimSpace(extractToolOutputText(item.RawOutput, item.Content))
	if strings.HasPrefix(outText, "Project:") {
		candidate := filepath.Clean(strings.TrimSpace(strings.TrimPrefix(outText, "Project:")))
		if filepath.IsAbs(candidate) {
			return candidate
		}
	}
	if len(args) > 0 {
		var inputArgs struct {
			Cwd string `json:"cwd"`
		}
		if json.Unmarshal(args, &inputArgs) == nil {
			candidate := filepath.Clean(strings.TrimSpace(inputArgs.Cwd))
			if filepath.IsAbs(candidate) {
				return candidate
			}
		}
	}
	return ""
}
