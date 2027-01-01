package acpbridge

import (
	"encoding/base64"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestExtractSwitchProjectEffect(t *testing.T) {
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

func TestWaitForReminderSurvivesReceiptLookupFailure(t *testing.T) {
	due := time.Now().UTC().Add(time.Hour).Truncate(time.Millisecond)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "unavailable", http.StatusServiceUnavailable)
	}))
	defer server.Close()
	b, err := New(Config{StateDir: t.TempDir(), FigureUpstreamURL: server.URL + "/mcp"})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	key := sessionKey{agentID: "agy", sessionID: "session"}
	header := `Reminders: [{"id":"w1","at":"` + due.Format(time.RFC3339Nano) + `","reason":"I'll check the build."}]` + "\nWall time: 0.1 seconds\nScript completed"
	deliver := func(id, output string) {
		encoded, err := json.Marshal(output)
		if err != nil {
			t.Fatal(err)
		}
		b.handleAgentNotification(key.agentID, "session/update", jsontext.Value(`{
			"sessionId":"session","update":{"sessionUpdate":"tool_call_update",
			"toolCallId":"`+id+`","status":"completed",
			"rawInput":{"serverName":"mekugi-code-mode","toolName":"wait","arguments":{"cell_id":"cell"}},
			"rawOutput":{"text":`+string(encoded)+`}}}`))
	}
	deliver("call", header)
	b.mu.Lock()
	got := b.wakeups[key]
	delete(b.wakeups, key)
	b.mu.Unlock()
	if len(got) != 1 || got[0].ID != "w1" || got[0].DueAtMs != due.UnixMilli() || got[0].Reason != "I'll check the build." {
		t.Fatalf("unexpected alarms: %+v", got)
	}
	deliver("call", header)
	deliver("fake", "Wall time: 0.1 seconds\nScript completed\nOutput:\n"+header)
	b.mu.Lock()
	defer b.mu.Unlock()
	if len(b.wakeups[key]) != 0 {
		t.Fatal("duplicate completion or printed text rescheduled the reminder")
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

func TestWakeupAndCwdPersistenceAndOverlay(t *testing.T) {
	stateDir := t.TempDir()
	b, err := New(Config{StateDir: stateDir})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	key := sessionKey{agentID: "acp", sessionID: "sess-1"}
	dueMs := time.Now().Add(30 * time.Minute).UnixMilli()
	b.recordSessionWakeup(key, SessionWakeup{
		ID:      "w1",
		DueAtMs: dueMs,
		Reason:  "Follow up",
	})
	b.recordSessionCwd(key, "/tmp/switched-repo ")

	// Overlay session/list response with persisted CWD.
	rawList := jsontext.Value(`{"sessions":[{"sessionId":"sess-1","cwd":"/tmp/old"},{"sessionId":"sess-2","cwd":"/tmp/keep"}]}`)
	patched := b.overlaySessionList("acp", rawList)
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
	if nextMap["acp:sess-1"] != dueMs/1000 {
		t.Fatalf("reloaded wakeup = %d, want %d", nextMap["acp:sess-1"], dueMs/1000)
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
	key := sessionKey{agentID: "acp", sessionID: "sess-cwd"}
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
		ID:         "acp",
		DefaultCwd: "/tmp/default-project",
		MCPServers: []MCPServerConfig{{
			Name: "mekugi-code-mode",
			Type: "http",
			URL:  "http://127.0.0.1:9999/mcp",
		}},
	}
	if err := mergeSessionParams(t.Context(), paramMap, cfg, false, "", ""); err != nil {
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
	s := b.sessions[key]
	got := s.title
	s.loading = true
	s.staging = &sessionTranscript{}
	b.mu.Unlock()
	update("first", "completed", "Restore drafts")
	update("second", "completed", "Verify recovery")
	for _, items := range [][]sessionItem{s.items, s.staging.items} {
		for i, want := range []struct{ from, to string }{
			{"null", "Restore drafts"},
			{`"Restore drafts"`, "Verify recovery"},
		} {
			if len(items) <= i {
				t.Fatalf("missing title change %d", i)
			}
			var changes []struct {
				Type string         `json:"type"`
				ID   string         `json:"id"`
				From jsontext.Value `json:"from"`
				To   string         `json:"to"`
			}
			item := items[i]
			if json.Unmarshal(item.MekugiItems, &changes) != nil || len(changes) != 1 ||
				changes[0].Type != "titleChange" || changes[0].ID != item.ToolCallID ||
				string(changes[0].From) != want.from || changes[0].To != want.to {
				t.Fatalf("unexpected title change for %s: %s", item.ToolCallID, item.MekugiItems)
			}
		}
	}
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
