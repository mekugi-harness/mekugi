package acpbridge

import (
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/internal/persistence"
)

const (
	managedSessionsFileName     = "managed-sessions.json"
	maxPersistedManagedSessions = 2048
)

type managedSessionRecord struct {
	AgentID   string `json:"agentId"`
	SessionID string `json:"sessionId"`
	UpdatedAt int64  `json:"updatedAt"`
}

type managedSessionsFile struct {
	Version  int                    `json:"version"`
	Sessions []managedSessionRecord `json:"sessions"`
}

func (b *Bridge) loadManagedSessions() {
	if b.stateDir == "" {
		return
	}
	data, err := os.ReadFile(filepath.Join(b.stateDir, managedSessionsFileName))
	if err != nil {
		return
	}
	var parsed managedSessionsFile
	if err := json.Unmarshal(data, &parsed); err != nil {
		return
	}
	for _, rec := range parsed.Sessions {
		aid := strings.TrimSpace(rec.AgentID)
		sid := strings.TrimSpace(rec.SessionID)
		if aid == "" || sid == "" {
			continue
		}
		b.managedSessions[sessionKey{agentID: aid, sessionID: sid}] = rec.UpdatedAt
	}
}

func (b *Bridge) isSessionManagedLocked(key sessionKey) bool {
	if key.agentID == "" || key.sessionID == "" {
		return false
	}
	_, ok := b.managedSessions[key]
	return ok
}

func (b *Bridge) markSessionManagedLocked(key sessionKey) (bool, []managedSessionRecord) {
	if key.agentID == "" || key.sessionID == "" {
		return false, nil
	}
	_, existed := b.managedSessions[key]
	b.managedSessions[key] = time.Now().Unix()
	if existed {
		return false, nil
	}
	if b.stateDir == "" {
		return true, nil
	}
	return true, b.snapshotManagedSessionsLocked()
}

func (b *Bridge) unmarkSessionManagedLocked(key sessionKey) (bool, []managedSessionRecord) {
	if _, existed := b.managedSessions[key]; !existed {
		return false, nil
	}
	delete(b.managedSessions, key)
	if b.stateDir == "" {
		return true, nil
	}
	return true, b.snapshotManagedSessionsLocked()
}

func (b *Bridge) promoteSessionManagedLocked(
	key sessionKey,
	sess *sessionState,
	cfg AgentConfig,
) (changed bool, snapshot []managedSessionRecord, usageUpdate *sessionUsage, subs []*wsClient) {
	changed, snapshot = b.markSessionManagedLocked(key)
	sess.startedByBridge = true
	if sess.usage != nil {
		rawSize := sess.usageRawSize
		if rawSize <= 0 {
			rawSize = sess.usage.Size
		}
		resolved := adapterForKind(cfg.Kind).ResolveSessionContextWindow(cfg, sess.usageModel, rawSize, sess.usage.Used, true)
		if resolved > 0 && resolved != sess.usage.Size {
			sess.usage.Size = resolved
			sess.usageSeq++
			u := *sess.usage
			usageUpdate = &u
			subs = sess.subscriberSliceLocked()
		}
	}
	return changed, snapshot, usageUpdate, subs
}

func (b *Bridge) snapshotManagedSessionsLocked() []managedSessionRecord {
	records := make([]managedSessionRecord, 0, len(b.managedSessions))
	for k, ts := range b.managedSessions {
		records = append(records, managedSessionRecord{
			AgentID:   k.agentID,
			SessionID: k.sessionID,
			UpdatedAt: ts,
		})
	}
	sort.Slice(records, func(i, j int) bool {
		if records[i].UpdatedAt != records[j].UpdatedAt {
			return records[i].UpdatedAt > records[j].UpdatedAt
		}
		if records[i].AgentID != records[j].AgentID {
			return records[i].AgentID < records[j].AgentID
		}
		return records[i].SessionID < records[j].SessionID
	})
	if len(records) > maxPersistedManagedSessions {
		for _, drop := range records[maxPersistedManagedSessions:] {
			delete(b.managedSessions, sessionKey{agentID: drop.AgentID, sessionID: drop.SessionID})
		}
		records = records[:maxPersistedManagedSessions]
	}
	return records
}

func (b *Bridge) persistManagedSessions(snapshot []managedSessionRecord) {
	if snapshot == nil {
		return
	}
	b.persistStateFile(managedSessionsFileName, &managedSessionsFile{Version: 1, Sessions: snapshot})
}

func (b *Bridge) persistStateFile(name string, snapshot any) {
	if b.stateDir == "" {
		return
	}
	encoded, err := json.Marshal(snapshot, json.Deterministic(true))
	if err != nil {
		return
	}
	b.persistMu.Lock()
	defer b.persistMu.Unlock()
	if err := persistence.EnsurePrivateDirectory(b.stateDir); err != nil {
		return
	}
	pattern := "." + strings.TrimSuffix(name, ".json") + "-*.tmp"
	_ = persistence.AtomicFile(filepath.Join(b.stateDir, name), pattern, encoded)
}

func (b *Bridge) broadcastUsageUpdate(clients []*wsClient, key sessionKey, usage sessionUsage) {
	if len(clients) == 0 {
		return
	}
	b.sendNotificationToClients(clients, "session/update", &struct {
		AgentID   string         `json:"agentId"`
		SessionID string         `json:"sessionId"`
		Update    map[string]any `json:"update"`
	}{
		AgentID:   key.agentID,
		SessionID: key.sessionID,
		Update: map[string]any{
			"sessionUpdate": "usage_update",
			"used":          usage.Used,
			"size":          usage.Size,
		},
	})
}
