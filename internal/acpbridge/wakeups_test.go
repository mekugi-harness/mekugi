package acpbridge

import (
	"encoding/base64"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestExtractScheduleWakeupAndSwitchProjectEffects(t *testing.T) {
	future := time.Now().UTC().Add(10 * time.Minute).Truncate(time.Millisecond)
	wakeItem := &sessionItem{
		ToolCallID: "tc-1",
		Title:      "MCP Tool schedule_wakeup",
		Status:     "completed",
		RawInput:   jsontext.Value(`{"toolName":"schedule_wakeup","arguments":{"after":"10m","reason":"Check build"}}`),
		RawOutput:  jsontext.Value(`{"text":"{\"id\":\"w1\",\"at\":\"` + future.Format(time.RFC3339Nano) + `\"}"}`),
	}
	_, args := extractMcpToolCall(wakeItem)
	w := extractScheduledWakeupEffect(wakeItem, args)
	if w == nil {
		t.Fatalf("expected scheduled wakeup effect")
	}
	if w.ID != "w1" || w.Reason != "Check build" || w.DueAtMs != future.UnixMilli() {
		t.Fatalf("unexpected wakeup: %+v", w)
	}

	pastItem := &sessionItem{
		ToolCallID: "tc-past",
		Title:      "MCP Tool schedule_wakeup",
		Status:     "completed",
		RawInput:   jsontext.Value(`{"after":"10m"}`),
		RawOutput:  jsontext.Value(`{"text":"{\"id\":\"w0\",\"at\":\"2020-01-01T00:00:00Z\"}"}`),
	}
	if extractScheduledWakeupEffect(pastItem, pastItem.RawInput) != nil {
		t.Fatalf("past wakeup should be ignored")
	}

	swItem := &sessionItem{
		ToolCallID: "tc-2",
		Title:      "MCP Tool switch_project",
		Status:     "completed",
		RawInput:   jsontext.Value(`{"cwd":"/tmp/other-proj"}`),
		RawOutput:  jsontext.Value(`{"text":"Project: /tmp/other-proj"}`),
	}
	if got := extractSwitchProjectCwdEffect(swItem); got != "/tmp/other-proj" {
		t.Fatalf("got cwd %q, want /tmp/other-proj", got)
	}
}

func TestCwdChangeFromLiveCellReceipt(t *testing.T) {
	s := &sessionState{toolIndex: map[string]int{"cell": 0}, items: []sessionItem{{ToolCallID: "cell", Status: "completed"}}}
	item := s.attachReceiptLocked("cell", codeModeReceipt{Items: jsontext.Value(`[{"type":"projectSwitch","to":"/work/next"}]`)})
	s.loading = true
	if s.takeCwdChangeLocked(item) != "" {
		t.Fatal("replayed receipt moved session")
	}
	s.loading = false
	if s.takeCwdChangeLocked(item) != "/work/next" || s.takeCwdChangeLocked(item) != "" {
		t.Fatal("expected one live transition")
	}
}

func TestSessionListOverlayKeepsRunningAndFoldsGeminiAliases(t *testing.T) {
	b, err := New(Config{StateDir: t.TempDir(), Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	draft := sessionKey{"gemini", "gemini-draft:d"}
	raw := sessionKey{"gemini", "c_1"}
	b.mu.Lock()
	b.managedSessions[draft] = 1
	b.managedSessions[raw] = 2
	b.getOrCreateSessionLocked(draft).activeTurn = true
	b.mu.Unlock()
	result := b.overlaySessionList("gemini", jsontext.Value(`{"sessions":[
		{"sessionId":"gemini-draft:d","_meta":{"remoteCid":"c_1","running":false,"pinned":true}},
		{"sessionId":"c_2","_meta":{"running":true}}
	]}`))
	var list struct {
		Sessions []struct {
			Meta struct {
				Running bool `json:"running"`
				Pinned  bool `json:"pinned"`
			} `json:"_meta"`
		} `json:"sessions"`
	}
	if json.Unmarshal(result, &list) != nil || len(list.Sessions) != 2 ||
		!list.Sessions[0].Meta.Running || !list.Sessions[0].Meta.Pinned || !list.Sessions[1].Meta.Running {
		t.Fatalf("activity or metadata lost: %s", result)
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.isSessionManagedLocked(raw) || b.managedSessions[draft] != 2 {
		t.Fatalf("duplicate managed sessions: %+v", b.managedSessions)
	}
}

func TestGeminiWakeupResumesIdleThread(t *testing.T) {
	b, err := New(Config{StateDir: t.TempDir(), Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	client := connectBridgeWS(t, b)
	params := map[string]string{"agentId": "gemini", "sessionId": "c_external"}
	if resp := client.call("bridge/session/attach", params); resp.Error != nil {
		t.Fatal(resp.Error)
	}
	due := time.Now().UTC().Add(time.Minute)
	b.handleAgentNotification("gemini", "session/update", jsontext.Value(`{
		"sessionId":"c_external",
		"update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1",
			"title":"Mekugi Devbox: schedule_wakeup","status":"completed",
			"rawInput":{"ServerName":"Mekugi Devbox","ToolName":"schedule_wakeup","Arguments":{"reason":"Check CI"}},
			"rawOutput":{"text":"{\"id\":\"w2\",\"at\":\"`+due.Format(time.RFC3339Nano)+`\"}"}}}`))
	for {
		msg := client.nextMsg()
		if msg.Method != "bridge/wakeups/changed" {
			continue
		}
		var change struct {
			NextAt map[string]int64 `json:"nextAt"`
		}
		if json.Unmarshal(msg.Params, &change) != nil || change.NextAt["gemini:c_external"] != due.Unix() {
			t.Fatalf("unexpected countdown: %s", msg.Params)
		}
		break
	}

	// Advance the actual alarm instead of sleeping through its countdown.
	b.mu.Lock()
	b.wakeups[sessionKey{"gemini", "c_external"}][0].DueAtMs = time.Now().UnixMilli()
	b.mu.Unlock()
	b.signalWakeupRunner()
	for {
		msg := client.nextMsg()
		if msg.Method == "session/update" && strings.Contains(string(msg.Params), "echo:Scheduled wake-up w2 is due.") {
			if !strings.Contains(string(msg.Params), "Check CI") {
				t.Fatalf("missing reminder label: %s", msg.Params)
			}
			break
		}
	}
}

func TestWakeupAndCwdPersistenceAndOverlay(t *testing.T) {
	stateDir := t.TempDir()
	b, err := New(Config{StateDir: stateDir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	key := sessionKey{agentID: "gemini", sessionID: "sess-1"}
	dueMs := time.Now().Add(30 * time.Minute).UnixMilli()
	b.recordSessionWakeup(key, SessionWakeup{
		ID:      "w1",
		DueAtMs: dueMs,
		Reason:  "Follow up",
	})
	b.recordSessionCwd(key, "/tmp/switched-repo ")

	// Overlay session/list response with persisted CWD.
	rawList := jsontext.Value(`{"sessions":[{"sessionId":"sess-1","cwd":"/tmp/old"},{"sessionId":"sess-2","cwd":"/tmp/keep"}]}`)
	patched := b.overlaySessionList("gemini", rawList)
	var decoded struct {
		Sessions []struct {
			SessionID string `json:"sessionId"`
			Cwd       string `json:"cwd"`
		} `json:"sessions"`
	}
	if err := json.Unmarshal(patched, &decoded); err != nil {
		t.Fatalf("unmarshal patched list: %v", err)
	}
	if decoded.Sessions[0].Cwd != "/tmp/switched-repo " || decoded.Sessions[1].Cwd != "/tmp/keep" {
		t.Fatalf("unexpected overlaid sessions: %+v", decoded.Sessions)
	}

	// Reload in a fresh Bridge to verify persistence across restarts.
	if _, err := os.Stat(filepath.Join(stateDir, wakeupsFileName)); err != nil {
		t.Fatalf("expected wakeups.json: %v", err)
	}
	if _, err := os.Stat(filepath.Join(stateDir, sessionOverridesFileName)); err != nil {
		t.Fatalf("expected session-cwds.json: %v", err)
	}
	b2, err := New(Config{StateDir: stateDir})
	if err != nil {
		t.Fatalf("New reload: %v", err)
	}
	defer func() { _ = b2.Close() }()

	b2.mu.Lock()
	nextMap := b2.nextWakeupsMapLocked()
	reloadedCwd := b2.sessionOverrides[key].Cwd
	b2.mu.Unlock()
	if nextMap["gemini:sess-1"] != dueMs/1000 {
		t.Fatalf("reloaded wakeup = %d, want %d", nextMap["gemini:sess-1"], dueMs/1000)
	}
	if reloadedCwd != "/tmp/switched-repo " {
		t.Fatalf("reloaded cwd = %q, want /tmp/switched-repo", reloadedCwd)
	}
	if !strings.HasPrefix(reloadedCwd, "/") {
		t.Fatalf("expected absolute path")
	}

	// Clearing the last session must replace both snapshots with empty arrays.
	b2.cleanupSession(key.agentID, key.sessionID)
	for name, field := range map[string]string{wakeupsFileName: "wakeups", sessionOverridesFileName: "sessions"} {
		data, err := os.ReadFile(filepath.Join(stateDir, name))
		if err != nil {
			t.Fatal(err)
		}
		var file map[string]jsontext.Value
		if err := json.Unmarshal(data, &file); err != nil {
			t.Fatal(err)
		}
		if string(file[field]) != "[]" {
			t.Errorf("%s after cleanup: want empty %s array, got %s", name, field, data)
		}
	}
}

func TestSessionLoadUsesPersistedSwitchedCwd(t *testing.T) {
	b := &Bridge{
		stateDir:         t.TempDir(),
		sessions:         make(map[sessionKey]*sessionState),
		sessionOverrides: make(map[sessionKey]sessionOverride),
	}
	key := sessionKey{agentID: "gemini", sessionID: "sess-cwd"}
	b.recordSessionCwd(key, "/tmp/專案 ")

	paramMap := map[string]jsontext.Value{
		"sessionId": jsontext.Value(`"sess-cwd"`),
		"cwd":       jsontext.Value(`"/tmp/original-project"`),
	}
	b.mu.Lock()
	savedCwd := b.sessionOverrides[key].Cwd
	b.mu.Unlock()
	if savedCwd != "/tmp/專案 " {
		t.Fatalf("savedCwd = %q, want /tmp/專案 ", savedCwd)
	}
	enc, err := json.Marshal(savedCwd)
	if err != nil {
		t.Fatalf("marshal savedCwd: %v", err)
	}
	paramMap["cwd"] = enc

	cfg := AgentConfig{
		ID:         "gemini",
		DefaultCwd: "/tmp/default-project",
		MCPServers: []MCPServerConfig{{
			Name: "mekugi-code-mode",
			Type: "http",
			URL:  "http://127.0.0.1:9999/mcp",
		}},
	}
	if err := mergeSessionParams(t.Context(), paramMap, cfg, false, ""); err != nil {
		t.Fatalf("mergeSessionParams: %v", err)
	}
	var servers []MCPServerConfig
	if err := json.Unmarshal(paramMap["mcpServers"], &servers); err != nil {
		t.Fatalf("unmarshal mcpServers: %v", err)
	}
	if len(servers) != 1 {
		t.Fatalf("len(servers) = %d, want 1", len(servers))
	}
	var gotWorkdir string
	for _, h := range servers[0].Headers {
		if h.Name == "X-Mekugi-Workdir-Base64" {
			decoded, err := base64.StdEncoding.DecodeString(h.Value)
			if err != nil {
				t.Fatal(err)
			}
			gotWorkdir = string(decoded)
		}
	}
	if gotWorkdir != "/tmp/專案 " {
		t.Fatalf("X-Mekugi-Workdir-Base64 = %q, want /tmp/專案 ", gotWorkdir)
	}
}

func TestAgyMcpTitleTracksCurrentTask(t *testing.T) {
	cfg := Config{StateDir: t.TempDir(), Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}}
	b, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	client := connectBridgeWS(t, b)
	if resp := client.call("bridge/agents/list", map[string]any{}); resp.Error != nil {
		t.Fatal(resp.Error)
	}
	update := func(id, status, title string) {
		b.handleAgentNotification("agy", "session/update", jsontext.Value(`{
			"sessionId":"s",
			"update":{"sessionUpdate":"tool_call_update","toolCallId":"`+id+`",
			"title":"MCP Tool title","status":"`+status+`",
			"rawOutput":{"text":"{\"mekugiTitle\":\"`+title+`\"}"}}}`))
	}
	for _, name := range []string{"Restore drafts", "Verify recovery"} {
		update(name, "completed", name)
		msg := client.nextMsg()
		var change struct {
			Agent   string `json:"agentId"`
			Session string `json:"sessionId"`
			Title   string `json:"title"`
		}
		if msg.Method != "bridge/session/title/changed" || json.Unmarshal(msg.Params, &change) != nil ||
			change.Agent != "agy" || change.Session != "s" || change.Title != name {
			t.Fatalf("unexpected rename: %+v", msg)
		}
	}
	update("Restore drafts", "completed", "Old")
	update("bad", "failed", "Failed")
	b.handleAgentNotification("agy", "session/update", jsontext.Value(`{"sessionId":"s","update":{"sessionUpdate":"session_info_update","title":"Old provider title"}}`))
	key := sessionKey{"agy", "s"}
	b.mu.Lock()
	got := b.sessions[key].title
	b.sessions[key].loading = true
	b.mu.Unlock()
	if got != "Verify recovery" {
		t.Fatal(got)
	}
	update("replayed", "completed", "From history")
	b.cleanupSession("agy", "s")
	reopened, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = reopened.Close() }()
	list := reopened.overlaySessionList("agy", jsontext.Value(`{"sessions":[{"sessionId":"s","title":"Old"},{"sessionId":"other","title":"Other"}]}`))
	if err := list.Canonicalize(); err != nil {
		t.Fatal(err)
	}
	if string(list) != `{"sessions":[{"sessionId":"s","title":"Verify recovery"},{"sessionId":"other","title":"Other"}]}` {
		t.Fatalf("restored list: %s", list)
	}
}
