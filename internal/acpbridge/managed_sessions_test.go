package acpbridge

import (
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func writeFakeAgyTranscript(t *testing.T, home, sessionID string, line string) {
	t.Helper()
	logDir := filepath.Join(home, ".gemini", "antigravity-cli", "brain", sessionID, ".system_generated", "logs")
	if err := os.MkdirAll(logDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(logDir, "transcript.jsonl"), []byte(line+"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
}

func lastUsageUpdate(t *testing.T, msgs []rpcMessage) (used, size int64, ok bool) {
	t.Helper()
	for _, n := range msgs {
		if n.Method != "session/update" {
			continue
		}
		var p struct {
			Update struct {
				SessionUpdate string `json:"sessionUpdate"`
				Used          int64  `json:"used"`
				Size          int64  `json:"size"`
			} `json:"update"`
		}
		if json.Unmarshal(n.Params, &p) == nil && p.Update.SessionUpdate == "usage_update" {
			used, size, ok = p.Update.Used, p.Update.Size, true
		}
	}
	return used, size, ok
}

func TestBridgeManagedSessionPersistsContextCapAcrossRestartAndEviction(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")
	stateDir := t.TempDir()

	cfg := helperAgentConfig(t, "agy", "agy")
	cfg.ContextWindow = 350_000

	b1, err := New(Config{Agents: []AgentConfig{cfg}, StateDir: stateDir})
	if err != nil {
		t.Fatal(err)
	}
	c1 := connectBridgeWS(t, b1)

	newResp := c1.call("session/new", map[string]any{
		"agentId":    "agy",
		"cwd":        "/tmp",
		"mcpServers": []any{},
	})
	if newResp.Error != nil {
		t.Fatalf("session/new error: %+v", newResp.Error)
	}
	var created struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &created); err != nil || created.SessionID == "" {
		t.Fatalf("parse session/new: err=%v result=%s", err, newResp.Result)
	}
	sid := created.SessionID

	// Initial turn reports 350k cap even though raw agy usage_update reports 1M.
	c1.buffered = nil
	promptResp := c1.call("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"prompt":    []map[string]any{{"type": "text", "text": "usage"}},
	})
	if promptResp.Error != nil {
		t.Fatalf("session/prompt error: %+v", promptResp.Error)
	}
	if used, size, ok := lastUsageUpdate(t, c1.buffered); !ok || used != 120_000 || size != 350_000 {
		t.Fatalf("initial usage_update = (%v, used=%d, size=%d), want (true, 120000, 350000)", ok, used, size)
	}

	// Simulate LRU eviction while bridge is still running.
	writeFakeAgyTranscript(t, fakeHome, sid, `{"step_index":89,"type":"PLANNER_RESPONSE","model":"gemini-4-neon-high","input_tokens":104107,"cache_read_tokens":0,"output_tokens":2963}`)
	b1.mu.Lock()
	delete(b1.sessions, sessionKey{agentID: "agy", sessionID: sid})
	b1.mu.Unlock()

	evictedSnapResp := c1.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"cwd":       "/tmp",
	})
	if evictedSnapResp.Error != nil {
		t.Fatalf("evicted snapshot error: %+v", evictedSnapResp.Error)
	}
	var evictedSnap sessionSnapshotResult
	if err := json.Unmarshal(evictedSnapResp.Result, &evictedSnap); err != nil {
		t.Fatalf("unmarshal evicted snapshot: %v", err)
	}
	if evictedSnap.Usage == nil || evictedSnap.Usage.Size != 350_000 {
		t.Fatalf("after LRU eviction usage = %+v, want Size=350000", evictedSnap.Usage)
	}

	// Simulate full connector restart with the same StateDir.
	if err := b1.Close(); err != nil {
		t.Fatalf("b1.Close: %v", err)
	}
	b2, err := New(Config{Agents: []AgentConfig{cfg}, StateDir: stateDir})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b2.Close() }()
	c2 := connectBridgeWS(t, b2)

	snapResp := c2.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"cwd":       "/tmp",
	})
	if snapResp.Error != nil {
		t.Fatalf("post-restart snapshot error: %+v", snapResp.Error)
	}
	var snap sessionSnapshotResult
	if err := json.Unmarshal(snapResp.Result, &snap); err != nil {
		t.Fatalf("unmarshal post-restart snapshot: %v", err)
	}
	if snap.Usage == nil || snap.Usage.Used != 107_070 || snap.Usage.Size != 350_000 {
		t.Fatalf("post-restart usage = %+v, want {Used:107070 Size:350000}", snap.Usage)
	}
	if !slices.Contains(snap.RuntimeFlags, "autoCompact=350k") {
		t.Fatalf("post-restart runtimeFlags = %v, want autoCompact=350k", snap.RuntimeFlags)
	}

	// Continuing the thread after restart must keep the 350k cap on live usage_update.
	c2.buffered = nil
	contResp := c2.call("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"prompt":    []map[string]any{{"type": "text", "text": "usage"}},
	})
	if contResp.Error != nil {
		t.Fatalf("post-restart session/prompt error: %+v", contResp.Error)
	}
	if used, size, ok := lastUsageUpdate(t, c2.buffered); !ok || used != 120_000 || size != 350_000 {
		t.Fatalf("post-restart usage_update = (%v, used=%d, size=%d), want (true, 120000, 350000)", ok, used, size)
	}

	// Closing the session removes it from persisted managed sessions.
	closeResp := c2.call("session/close", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
	})
	if closeResp.Error != nil {
		t.Fatalf("session/close error: %+v", closeResp.Error)
	}
	_ = b2.Close()
	b3, err := New(Config{Agents: []AgentConfig{cfg}, StateDir: stateDir})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b3.Close() }()
	b3.mu.Lock()
	stillManaged := b3.isSessionManagedLocked(sessionKey{agentID: "agy", sessionID: sid})
	b3.mu.Unlock()
	if stillManaged {
		t.Fatalf("closed session %q should not remain persisted as managed", sid)
	}
}

func TestPromptPromotesReloadedSessionToBridgeManagedCap(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")
	stateDir := t.TempDir()

	cfg := helperAgentConfig(t, "agy", "agy")
	cfg.ContextWindow = 350_000
	b, err := New(Config{Agents: []AgentConfig{cfg}, StateDir: stateDir})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	c := connectBridgeWS(t, b)

	const sid = "usage-replay-ext"
	snapResp := c.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"cwd":       "/tmp",
	})
	if snapResp.Error != nil {
		t.Fatalf("initial snapshot error: %+v", snapResp.Error)
	}
	var snap sessionSnapshotResult
	if err := json.Unmarshal(snapResp.Result, &snap); err != nil {
		t.Fatal(err)
	}
	// Unmanaged external session initially displays raw 1M model window.
	if snap.Usage == nil || snap.Usage.Size != 1_000_000 {
		t.Fatalf("initial external usage = %+v, want Size=1000000", snap.Usage)
	}

	// Prompting through the bridge runs under the bridge agy worker (350k cap).
	c.buffered = nil
	promptResp := c.call("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"prompt":    []map[string]any{{"type": "text", "text": "usage"}},
	})
	if promptResp.Error != nil {
		t.Fatalf("session/prompt error: %+v", promptResp.Error)
	}
	if used, size, ok := lastUsageUpdate(t, c.buffered); !ok || used != 120_000 || size != 350_000 {
		t.Fatalf("promoted usage_update = (%v, used=%d, size=%d), want (true, 120000, 350000)", ok, used, size)
	}
}

func TestPercentageContextWindowNotDoubleAppliedOnSnapshotReplay(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")
	stateDir := t.TempDir()

	cfg := helperAgentConfig(t, "agy", "agy")
	cfg.ContextWindow = 0
	cfg.ContextWindowPercent = 35
	b, err := New(Config{Agents: []AgentConfig{cfg}, StateDir: stateDir})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	const sid = "usage-replay-pct"
	b.mu.Lock()
	b.markSessionManagedLocked(sessionKey{agentID: "agy", sessionID: sid})
	b.mu.Unlock()

	c := connectBridgeWS(t, b)
	snapResp := c.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sid,
		"cwd":       "/tmp",
	})
	if snapResp.Error != nil {
		t.Fatalf("snapshot error: %+v", snapResp.Error)
	}
	var snap sessionSnapshotResult
	if err := json.Unmarshal(snapResp.Result, &snap); err != nil {
		t.Fatal(err)
	}
	if snap.Usage == nil || snap.Usage.Used != 110_000 || snap.Usage.Size != 350_000 {
		t.Fatalf("percentage replay usage = %+v, want {Used:110000 Size:350000}", snap.Usage)
	}
}
