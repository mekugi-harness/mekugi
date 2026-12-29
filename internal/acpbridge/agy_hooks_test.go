package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestParseAgyHookBlock(t *testing.T) {
	stopRow := agyTranscriptHookRow{
		StepIndex: 230,
		Type:      "SYSTEM_MESSAGE",
		CreatedAt: "2026-12-29T08:16:06Z",
		Content: "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n" +
			"<SYSTEM_MESSAGE>\nStop hook blocked termination: Notice: 'main' has landed 2 new commits.\nConsider rebasing.\n</SYSTEM_MESSAGE>",
	}
	got, ok := parseAgyHookBlock(stopRow)
	if !ok {
		t.Fatal("expected stop hook block to parse")
	}
	if got.StepIndex != 230 {
		t.Fatalf("StepIndex = %d, want 230", got.StepIndex)
	}
	if got.Hook.Event != "stop" || got.Hook.Status != "blocked" {
		t.Fatalf("unexpected hook header: %+v", got.Hook)
	}
	if got.Hook.Text != "Notice: 'main' has landed 2 new commits.\nConsider rebasing." {
		t.Fatalf("unexpected hook text: %q", got.Hook.Text)
	}
	if got.Hook.ObservedAt == 0 {
		t.Fatal("expected non-zero ObservedAt timestamp")
	}

	// Routine SessionStart injections and non-hook system messages must not be treated as hook blocks.
	for _, content := range []string{
		"<SYSTEM_MESSAGE>\nThe following system message was injected by a SessionStart hook:\n<project></project>\n</SYSTEM_MESSAGE>",
		"<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-29T09:05:10Z sender=system content=hello\n</SYSTEM_MESSAGE>",
	} {
		if _, ok := parseAgyHookBlock(agyTranscriptHookRow{
			StepIndex: 1,
			Type:      "SYSTEM_MESSAGE",
			Content:   content,
		}); ok {
			t.Fatalf("unexpectedly parsed non-block system message: %q", content)
		}
	}
}

func TestMergeAgyHooksIntoTranscriptOrderAndToolIndex(t *testing.T) {
	staging := &sessionTranscript{
		items: []sessionItem{
			{Kind: "user", ID: "u-0", Text: "Fix it"},
			{Kind: "thought", ID: "th-1", Text: "Plan", stepIndex: 229},
			{Kind: "assistant", ID: "a-2", Text: "Done.\n<follow_up_actions><action>Deploy</action></follow_up_actions>", stepIndex: 229},
			{Kind: "tool", ID: "tc-3", ToolCallID: "call-git", Title: "MCP Tool exec"},
			{Kind: "assistant", ID: "a-4", Text: "Verified.", stepIndex: 233},
		},
		toolIndex: map[string]int{"call-git": 3},
	}

	hooks := []agyTranscriptHook{
		{
			StepIndex: 230,
			Hook: sessionHook{
				Event:  "stop",
				Status: "blocked",
				Text:   "Notice: 'main' moved.",
			},
		},
	}

	maxStep := mergeAgyHooksIntoTranscript(staging, hooks)
	if maxStep != 230 {
		t.Fatalf("maxStep = %d, want 230", maxStep)
	}
	if len(staging.items) != 6 {
		t.Fatalf("len(items) = %d, want 6", len(staging.items))
	}
	if staging.items[3].Kind != "hook" || staging.items[3].ID != "hook-step-230" {
		t.Fatalf("expected hook at index 3, got %+v", staging.items[3])
	}
	if staging.items[4].Kind != "tool" || staging.toolIndex["call-git"] != 4 {
		t.Fatalf("toolIndex not rebuilt after hook insert: idx=%d item=%+v", staging.toolIndex["call-git"], staging.items[4])
	}

	// Re-merging the same hook is idempotent.
	mergeAgyHooksIntoTranscript(staging, hooks)
	if len(staging.items) != 6 {
		t.Fatalf("duplicate hook inserted: len=%d", len(staging.items))
	}
}

func TestAppendAnswerSplitsDistinctMessageIDs(t *testing.T) {
	sess := &sessionState{}
	items := &sess.items

	raw1 := jsontext.Value(`{"sessionUpdate":"agent_message_chunk","messageId":"step-72","content":{"type":"text","text":"First reply."}}`)
	raw2 := jsontext.Value(`{"sessionUpdate":"agent_message_chunk","messageId":"step-72","content":{"type":"text","text":" More."}}`)
	raw3 := jsontext.Value(`{"sessionUpdate":"agent_message_chunk","messageId":"step-74","content":{"type":"text","text":"Second reply."}}`)

	sess.appendAnswerLocked(items, raw1)
	sess.appendAnswerLocked(items, raw2)
	sess.appendAnswerLocked(items, raw3)

	if len(sess.items) != 2 {
		t.Fatalf("expected 2 assistant items for distinct messageIds, got %d: %+v", len(sess.items), sess.items)
	}
	if sess.items[0].Text != "First reply. More." || sess.items[0].stepIndex != 72 {
		t.Fatalf("unexpected first item: %+v", sess.items[0])
	}
	if sess.items[1].Text != "Second reply." || sess.items[1].stepIndex != 74 {
		t.Fatalf("unexpected second item: %+v", sess.items[1])
	}
}

func TestLastReplySkipsTrailingHooks(t *testing.T) {
	items := []sessionItem{
		{Kind: "user", ID: "u-0", Text: "Run checks"},
		{Kind: "assistant", ID: "a-1", Text: "All green.\n<follow_up_actions><action>Ship</action></follow_up_actions>"},
		{Kind: "hook", ID: "hook-step-73", Hook: &sessionHook{Event: "stop", Status: "blocked", Text: "Main moved"}},
	}
	if got := lastReply(items); !strings.HasPrefix(got, "All green.") {
		t.Fatalf("lastReply skipped trailing hook failed: got %q", got)
	}
	items = append(items, sessionItem{Kind: "user", ID: "u-2", Text: "Ship"})
	if got := lastReply(items); got != "" {
		t.Fatalf("expected empty lastReply after user message, got %q", got)
	}
}

func TestLiveAgyHookBroadcastBeforeNextStep(t *testing.T) {
	tmpDir := t.TempDir()
	sessionID := "live-hook-session"
	transcriptPath := filepath.Join(tmpDir, "antigravity-cli", "brain", sessionID, ".system_generated", "logs", "transcript.jsonl")
	if err := os.MkdirAll(filepath.Dir(transcriptPath), 0o700); err != nil {
		t.Fatal(err)
	}

	b, err := New(Config{
		Agents: []AgentConfig{
			{
				ID:      "agy",
				Kind:    "agy",
				Command: "agy",
				Args:    []string{"acp", "--gemini-dir", tmpDir},
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	key := sessionKey{agentID: "agy", sessionID: sessionID}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	client := &wsClient{ctx: ctx, cancel: cancel, notifyCh: make(chan struct{}, 1)}
	b.mu.Lock()
	sess := b.getOrCreateSessionLocked(key)
	sess.activeTurn = true
	sess.subscribers[client] = struct{}{}
	b.mu.Unlock()

	// Step 72 assistant reply arrives live.
	b.handleAgentNotification("agy", "session/update", jsontext.Value(`{"sessionId":"live-hook-session","update":{"sessionUpdate":"agent_message_chunk","messageId":"step-72","content":{"type":"text","text":"Proposal ready.\n<follow_up_actions><action>Implement</action></follow_up_actions>"}}}`))

	// AGY writes Stop hook block at step 73 to transcript.jsonl.
	line, err := json.Marshal(agyTranscriptHookRow{
		StepIndex: 73,
		Type:      "SYSTEM_MESSAGE",
		CreatedAt: "2026-12-29T09:56:12Z",
		Content:   "<SYSTEM_MESSAGE>\nStop hook blocked termination: Notice: 'main' was updated.\n</SYSTEM_MESSAGE>",
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(transcriptPath, append(line, '\n'), 0o600); err != nil {
		t.Fatal(err)
	}

	// Step 74 thought arrives live; bridge must emit step 73 hook first.
	b.handleAgentNotification("agy", "session/update", jsontext.Value(`{"sessionId":"live-hook-session","update":{"sessionUpdate":"agent_thought_chunk","messageId":"step-74","content":{"type":"text","text":"Checking main."}}}`))

	client.mu.Lock()
	msgs := append([][]byte(nil), client.queue...)
	client.mu.Unlock()
	var kinds []string
	for _, raw := range msgs {
		var env struct {
			Params struct {
				Update struct {
					SessionUpdate string       `json:"sessionUpdate"`
					ItemID        string       `json:"itemId"`
					Hook          *sessionHook `json:"hook"`
				} `json:"update"`
			} `json:"params"`
		}
		if err := json.Unmarshal(raw, &env); err == nil {
			kinds = append(kinds, env.Params.Update.SessionUpdate)
			if env.Params.Update.SessionUpdate == "hook" {
				if env.Params.Update.ItemID != "hook-step-73" || env.Params.Update.Hook == nil || env.Params.Update.Hook.Status != "blocked" {
					t.Fatalf("unexpected hook notification: %+v", env.Params.Update)
				}
			}
		}
	}
	want := []string{"agent_message_chunk", "hook", "agent_thought_chunk"}
	if strings.Join(kinds, ",") != strings.Join(want, ",") {
		t.Fatalf("wire update order = %v, want %v", kinds, want)
	}
}
