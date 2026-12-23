package acpbridge

import (
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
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
	if !working || activity != "Waiting for 1 background task" {
		t.Fatalf("main activity = (%v, %q), want (true, Waiting for 1 background task)", working, activity)
	}
	if len(tasks) != 1 || tasks[0].ProcessID != "task-2" || tasks[0].Command != "just webui-check" || tasks[0].Stoppable {
		t.Fatalf("tasks = %+v", tasks)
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
				{"mcpSessionId":"mcp-2","acpSessionId":"sess-b","processId":"9","command":"other","workdir":"/repo"}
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

	procs := b.fetchCodeModeMCPProcesses(t.Context(), "sess-a", "/repo")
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
	if after := b.fetchCodeModeMCPProcesses(t.Context(), "sess-a", "/repo"); len(after) != 0 {
		t.Fatalf("expected 0 processes after stop, got %+v", after)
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
}
