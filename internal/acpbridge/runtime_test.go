package acpbridge

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestDiscoverAgySubagentsAndMainTranscriptActivity(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	cfg := AgentConfig{ID: "agy", Kind: "agy"}

	const parentID = "parent-sess-1"
	const subDoneID = "sub-done-1"
	const subWorkID = "sub-work-2"

	dataDir := filepath.Join(fakeHome, ".gemini", "antigravity-cli")
	subDir := filepath.Join(dataDir, "brain", parentID, ".system_generated", "subagents")
	if err := os.MkdirAll(subDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(
		filepath.Join(subDir, subDoneID+".json"),
		[]byte(`{"conversationId":"`+subDoneID+`","subagentDescriptor":{"typeName":"investigator","role":"Adversarial Code Reviewer"},"state":"SUBAGENT_STATE_ALIVE","spawnStepIndex":10}`),
		0o600,
	); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(
		filepath.Join(subDir, subWorkID+".json"),
		[]byte(`{"conversationId":"`+subWorkID+`","subagentDescriptor":{"typeName":"investigator","role":"PR #262 Watch Monitor"},"state":"SUBAGENT_STATE_ALIVE","spawnStepIndex":20}`),
		0o600,
	); err != nil {
		t.Fatal(err)
	}

	nowStr := time.Now().UTC().Format(time.RFC3339Nano)
	writeTranscript := func(id, content string) {
		dir := filepath.Join(dataDir, "brain", id, ".system_generated", "logs")
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "transcript.jsonl"), []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}

	// Subagent 1: finished cleanly (PLANNER_RESPONSE with no tool_calls).
	writeTranscript(subDoneID,
		`{"step_index":5,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"`+nowStr+`","model":"gemini-4-neon-high","input_tokens":4000,"cache_read_tokens":96000,"output_tokens":500}`+"\n",
	)
	// Subagent 2: actively running a command (PLANNER_RESPONSE with tool_calls).
	writeTranscript(subWorkID,
		`{"step_index":8,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"`+nowStr+`","model":"gemini-4-hydrogen-tiered-high","input_tokens":2000,"cache_read_tokens":50000,"output_tokens":100,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"gh-pr-watch 262\""}}]}`+"\n",
	)

	subs := discoverAgySubagents(cfg, parentID)
	if len(subs) != 2 {
		t.Fatalf("got %d subagents, want 2: %+v", len(subs), subs)
	}
	if subs[0].Label != "Adversarial Code Reviewer" || subs[0].State != "idle" || subs[0].Context == nil || *subs[0].Context != 100500 {
		t.Fatalf("sub[0] = %+v", subs[0])
	}
	if subs[1].Label != "PR #262 Watch Monitor" || subs[1].State != "working" || subs[1].Activity != "Running command" {
		t.Fatalf("sub[1] = %+v", subs[1])
	}

	// Main transcript has one completed task-1 and one active task-2.
	writeTranscript(parentID,
		`{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"`+nowStr+`","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"just test-one\""}}]}`+"\n"+
			`{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"`+nowStr+`","content":"Tool is running as a background task with task id: `+parentID+`/task-1"}`+"\n"+
			`{"step_index":3,"type":"SYSTEM_MESSAGE","status":"DONE","created_at":"`+nowStr+`","content":"Task id \"`+parentID+`/task-1\" finished with result:"}`+"\n"+
			`{"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"`+nowStr+`","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"just webui-check\""}}]}`+"\n"+
			`{"step_index":5,"type":"GENERIC","status":"DONE","created_at":"`+nowStr+`","content":"Tool is running as a background task with task id: `+parentID+`/task-2"}`+"\n"+
			`{"step_index":6,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"`+nowStr+`"}`+"\n",
	)

	working, activity, tasks := inspectAgyMainTranscript(cfg, parentID, time.Time{})
	if !working || activity != "Waiting for just webui-check" {
		t.Fatalf("main activity = (%v, %q), want (true, Waiting for just webui-check)", working, activity)
	}
	if len(tasks) != 1 || tasks[0].ProcessID != "task-2" || tasks[0].Command != "just webui-check" || tasks[0].Stoppable {
		t.Fatalf("tasks = %+v", tasks)
	}
}

func TestCommandLead(t *testing.T) {
	for command, want := range map[string]string{
		"just test":                "just test",
		" just fmt \n just test\n": "just fmt …",
		strings.Repeat("é", 200):   strings.Repeat("é", 119) + "…",
	} {
		if got := commandLead(command); got != want {
			t.Errorf("commandLead(%q) = %q, want %q", command, got, want)
		}
	}
}

func TestCodeModeMCPProcessListAndStop(t *testing.T) {
	var stopped atomic.Bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer test-secret" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		switch {
		case r.Method == http.MethodGet && r.URL.Path == "/processes":
			if stopped.Load() {
				_, _ = w.Write([]byte(`{"processes":[]}`))
				return
			}
			_, _ = w.Write([]byte(`{"processes":[
				{"mcpSessionId":"mcp-1","acpSessionId":"sess-a","processId":"7","command":"sleep 30","workdir":"/repo"},
				{"mcpSessionId":"mcp-2","acpSessionId":"sess-b","processId":"9","command":"other","workdir":"/repo"},
				{"mcpSessionId":"mcp-3","acpSessionId":"","processId":"11","command":"unowned","workdir":"/repo"},
				{"mcpSessionId":"mcp-4","processId":"12","command":"missing-owner","workdir":"/repo"}
			]}`))
		case r.Method == http.MethodPost && r.URL.Path == "/processes/mcp-1/7/stop":
			stopped.Store(true)
			_, _ = w.Write([]byte(`{"stopped":true}`))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	cfg := helperAgentConfig(t, "agy", "acp")
	b, err := New(Config{
		Agents:              []AgentConfig{cfg},
		FigureDir:           t.TempDir(),
		FigureUpstreamURL:   srv.URL + "/mcp",
		FigureUpstreamToken: "test-secret",
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	procs := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-a")
	if len(procs) != 1 || procs[0].ProcessID != "7" || procs[0].MCPSessionID != "mcp-1" || !procs[0].Stoppable {
		t.Fatalf("procs = %+v", procs)
	}

	client := connectBridgeWS(t, b)
	resp := client.call("bridge/process/stop", map[string]any{
		"agentId":      "agy",
		"sessionId":    "sess-a",
		"mcpSessionId": "mcp-1",
		"processId":    "7",
	})
	if resp.Error != nil {
		t.Fatalf("bridge/process/stop error: %+v", resp.Error)
	}
	var out struct {
		Stopped bool `json:"stopped"`
	}
	if err := json.Unmarshal(resp.Result, &out); err != nil || !out.Stopped {
		t.Fatalf("stop result = %s (err=%v)", resp.Result, err)
	}
	if after := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-a"); len(after) != 0 {
		t.Fatalf("expected 0 processes after stop, got %+v", after)
	}
	if finished := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-finished"); len(finished) != 0 {
		t.Fatalf("expected 0 processes for finished session sharing workdir, got %+v", finished)
	}
}

func TestCodeModeMCPPendingOwnerAttributionForNewAndForkSessions(t *testing.T) {
	ownerToken := newPendingMCPSessionOwner()
	if ownerToken == "" {
		t.Fatal("expected non-empty pending owner token")
	}
	cfg := AgentConfig{
		ID:         "agy",
		Kind:       "agy",
		DefaultCwd: "/repo",
		MCPServers: []MCPServerConfig{{
			Name: "mekugi-code-mode",
			Type: "http",
			URL:  "http://127.0.0.1:9999/mcp",
		}},
	}
	params := map[string]jsontext.Value{
		"sessionId": jsontext.Value(`"parent-sess"`),
	}
	if err := mergeSessionParams(t.Context(), params, cfg, true, ownerToken, ""); err != nil {
		t.Fatalf("mergeSessionParams: %v", err)
	}
	var servers []MCPServerConfig
	if err := json.Unmarshal(params["mcpServers"], &servers); err != nil {
		t.Fatalf("unmarshal mcpServers: %v", err)
	}
	if len(servers) != 1 {
		t.Fatalf("servers = %+v, want 1", servers)
	}
	var gotOwner string
	for _, h := range servers[0].Headers {
		if h.Name == "X-Mekugi-Acp-Session" {
			gotOwner = h.Value
		}
	}
	if gotOwner != ownerToken {
		t.Fatalf("X-Mekugi-Acp-Session = %q, want %q (not parent-sess)", gotOwner, ownerToken)
	}

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodGet && r.URL.Path == "/processes" {
			_, _ = w.Write([]byte(`{"processes":[
				{"mcpSessionId":"mcp-new","acpSessionId":"` + ownerToken + `","processId":"3","command":"go test","workdir":"/repo"},
				{"mcpSessionId":"mcp-unowned","acpSessionId":"","processId":"4","command":"leaked","workdir":"/repo"}
			]}`))
			return
		}
		w.WriteHeader(http.StatusNotFound)
	}))
	defer srv.Close()

	b, err := New(Config{
		Agents:            []AgentConfig{helperAgentConfig(t, "agy", "acp")},
		FigureDir:         t.TempDir(),
		FigureUpstreamURL: srv.URL + "/mcp",
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	b.mu.Lock()
	b.sessionMCPOwners[sessionKey{agentID: "agy", sessionID: "sess-new"}] = ownerToken
	b.mu.Unlock()

	if procs := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-new"); len(procs) != 1 || procs[0].ProcessID != "3" {
		t.Fatalf("owner session procs = %+v, want only process 3", procs)
	}
	if procs := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-other"); len(procs) != 0 {
		t.Fatalf("sibling session procs = %+v, want none", procs)
	}
	b.cleanupSession("agy", "sess-new")
	if procs := b.fetchCodeModeMCPProcesses(t.Context(), "agy", "sess-new"); len(procs) != 0 {
		t.Fatalf("after cleanupSession procs = %+v, want none", procs)
	}
}

func TestClassifyAgyTailActivityCanceledAndSuppressed(t *testing.T) {
	now := time.Now().UTC()
	canceledRow := agyTranscriptTailLine{
		Type:      "GENERIC",
		Status:    "CANCELED",
		CreatedAt: now.Format(time.RFC3339Nano),
		Content:   "Step was canceled",
	}
	if working, act := classifyAgyTailActivity([]agyTranscriptTailLine{canceledRow}); working || act != "" {
		t.Fatalf("canceled row = (%v, %q), want (false, empty)", working, act)
	}

	recentGeneric := agyTranscriptTailLine{
		Type:      "GENERIC",
		Status:    "DONE",
		CreatedAt: now.Add(-5 * time.Second).Format(time.RFC3339Nano),
		Content:   "Script completed",
	}
	// Without suppression, a recent GENERIC row indicates thinking.
	if working, act := classifyAgyTailActivity([]agyTranscriptTailLine{recentGeneric}); !working || act != "Thinking" {
		t.Fatalf("recent generic = (%v, %q), want (true, Thinking)", working, act)
	}
	// After the bridge cancelled or ended the turn at now, the older GENERIC row is suppressed.
	if working, act := classifyAgyTailActivityAfter([]agyTranscriptTailLine{recentGeneric}, now); working || act != "" {
		t.Fatalf("suppressed generic = (%v, %q), want (false, empty)", working, act)
	}
	// A newer external row appended after notBefore still reports activity.
	newerGeneric := agyTranscriptTailLine{
		Type:      "GENERIC",
		Status:    "DONE",
		CreatedAt: now.Add(2 * time.Second).Format(time.RFC3339Nano),
		Content:   "New external step",
	}
	if working, act := classifyAgyTailActivityAfter([]agyTranscriptTailLine{newerGeneric}, now); !working || act != "Thinking" {
		t.Fatalf("newer generic = (%v, %q), want (true, Thinking)", working, act)
	}

	// The turn's latest thought replaces the generic label until the next prompt.
	thought := agyTranscriptTailLine{Type: "PLANNER_RESPONSE", Status: "DONE", Thinking: "\n**Tracing `activity`**\nMore detail"}
	rows := []agyTranscriptTailLine{thought, recentGeneric}
	if working, act := classifyAgyTailActivity(rows); !working || act != "Tracing activity" {
		t.Fatalf("thought = (%v, %q), want (true, Tracing activity)", working, act)
	}
	if working, act := classifyAgyTailActivityAfter(rows, now); working || act != "" {
		t.Fatalf("finished thought = (%v, %q), want (false, empty)", working, act)
	}
	prompt := agyTranscriptTailLine{Type: "USER_INPUT", Status: "DONE", CreatedAt: recentGeneric.CreatedAt}
	if working, act := classifyAgyTailActivity([]agyTranscriptTailLine{thought, prompt}); !working || act != "Thinking" {
		t.Fatalf("new prompt = (%v, %q), want (true, Thinking)", working, act)
	}
}

func TestBindMCPSessionOwnerAndDedupe(t *testing.T) {
	var calls int
	var gotPath, gotAuth, gotOwner string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls++
		gotPath = r.URL.Path
		gotAuth = r.Header.Get("Authorization")
		var body struct {
			ACPSessionID string `json:"acpSessionId"`
		}
		if err := json.UnmarshalRead(r.Body, &body); err != nil {
			t.Errorf("unmarshal body: %v", err)
		}
		gotOwner = body.ACPSessionID
		w.WriteHeader(http.StatusNoContent)
	}))
	defer srv.Close()

	b, err := New(Config{
		FigureUpstreamURL:   srv.URL + "/mcp",
		FigureUpstreamToken: "secret-tok",
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	b.bindMCPSessionOwner(t.Context(), "acp-sess-1", "mcp-sess-9")
	b.bindMCPSessionOwner(t.Context(), "acp-sess-1", "mcp-sess-9")
	if calls != 1 {
		t.Fatalf("calls = %d, want 1 (deduped)", calls)
	}
	if gotPath != "/sessions/mcp-sess-9/owner" {
		t.Fatalf("path = %q, want /sessions/mcp-sess-9/owner", gotPath)
	}
	if gotAuth != "Bearer secret-tok" {
		t.Fatalf("auth = %q, want Bearer secret-tok", gotAuth)
	}
	if gotOwner != "acp-sess-1" {
		t.Fatalf("owner = %q, want acp-sess-1", gotOwner)
	}
}
