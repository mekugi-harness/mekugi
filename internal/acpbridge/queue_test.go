package acpbridge

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"strings"
	"testing"
)

func TestSessionQueueAddTakeDrainAndSteer(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	newResp := client.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn and wait for its first update.
	holdID := client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	firstUpdate := client.nextMsg()
	if firstUpdate.Method != "session/update" || !strings.Contains(string(firstUpdate.Params), "before-disconnect") {
		t.Fatalf("expected before-disconnect update, got %+v", firstUpdate)
	}

	// A large resource must fail before the queue mutates or the socket drops.
	tooLarge := client.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt": []map[string]any{{
			"type": "resource",
			"resource": map[string]string{
				"uri":      "attachment://upload/test.mov",
				"mimeType": "video/quicktime",
				"blob":     strings.Repeat("AAAA", 2<<20),
			},
		}},
	})
	if tooLarge.Error == nil || !strings.Contains(tooLarge.Error.Message, "ACP queue") {
		t.Fatal("expected a queue size error")
	}

	// Queue two follow-up messages while the turn is active.
	add1 := client.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"text":      "first queued",
		"prompt":    []map[string]any{{"type": "text", "text": "first queued"}},
	})
	if add1.Error != nil {
		t.Fatalf("queue/add 1 error: %+v", add1.Error)
	}
	var add1Out struct {
		Item   QueuedMessage   `json:"item"`
		Queued []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(add1.Result, &add1Out); err != nil {
		t.Fatalf("unmarshal add1: %v", err)
	}
	if add1Out.Item.ID == "" || len(add1Out.Queued) != 1 || add1Out.Queued[0].Text != "first queued" {
		t.Fatalf("unexpected add1 output: %+v", add1Out)
	}

	add2 := client.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"text":      "second queued",
		"images":    []map[string]any{{"data": "AA==", "mimeType": "image/png"}},
		"prompt":    []map[string]any{{"type": "text", "text": "second queued"}},
	})
	if add2.Error != nil {
		t.Fatalf("queue/add 2 error: %+v", add2.Error)
	}
	var add2Out struct {
		Item   QueuedMessage   `json:"item"`
		Queued []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(add2.Result, &add2Out); err != nil {
		t.Fatalf("unmarshal add2: %v", err)
	}
	if len(add2Out.Queued) != 2 {
		t.Fatalf("expected 2 queued messages, got %d", len(add2Out.Queued))
	}

	// Reattaching client sees both queued messages.
	client2 := connectBridgeWS(t, b)
	attachResp := client2.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	var attachOut struct {
		ActiveTurn bool            `json:"activeTurn"`
		Queued     []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(attachResp.Result, &attachOut); err != nil {
		t.Fatalf("unmarshal attach: %v", err)
	}
	if !attachOut.ActiveTurn || len(attachOut.Queued) != 2 {
		t.Fatalf("expected activeTurn=true and 2 queued on attach, got %+v", attachOut)
	}

	// Take the second queued message for editing; attachments survive intact.
	takeResp := client2.call("bridge/session/queue/take", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"id":        add2Out.Item.ID,
	})
	if takeResp.Error != nil {
		t.Fatalf("queue/take error: %+v", takeResp.Error)
	}
	var takeOut struct {
		Item   QueuedMessage   `json:"item"`
		Queued []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(takeResp.Result, &takeOut); err != nil {
		t.Fatalf("unmarshal take: %v", err)
	}
	if takeOut.Item.Text != "second queued" || len(takeOut.Item.Images) != 1 || len(takeOut.Queued) != 1 {
		t.Fatalf("unexpected take output: %+v", takeOut)
	}

	// Release the held turn; the remaining queued message must auto-drain and finish.
	relResp := client2.call("session/set_mode", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"modeId":    "release",
	})
	if relResp.Error != nil {
		t.Fatalf("release error: %+v", relResp.Error)
	}

	var gotHoldResp, gotDrainedStart, gotDrainedReply, gotTurnEnded bool
	for range 20 {
		msg := client.nextMsg()
		switch {
		case string(msg.ID) == `"`+holdID+`"`:
			gotHoldResp = true
		case msg.Method == "bridge/session/prompt/started" && strings.Contains(string(msg.Params), "first queued"):
			gotDrainedStart = true
		case msg.Method == "session/update" && strings.Contains(string(msg.Params), "echo:first queued"):
			gotDrainedReply = true
		case msg.Method == "bridge/session/turn/ended":
			gotTurnEnded = true
		}
		if gotHoldResp && gotDrainedStart && gotDrainedReply && gotTurnEnded {
			break
		}
	}
	if !gotHoldResp || !gotDrainedStart || !gotDrainedReply || !gotTurnEnded {
		t.Fatalf("auto-drain incomplete: hold=%v started=%v reply=%v ended=%v",
			gotHoldResp, gotDrainedStart, gotDrainedReply, gotTurnEnded)
	}

	// Queueing on an idle session starts immediately instead of stranding.
	idleAdd := client2.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"text":      "idle send",
		"prompt":    []map[string]any{{"type": "text", "text": "idle send"}},
	})
	if idleAdd.Error != nil {
		t.Fatalf("idle queue/add error: %+v", idleAdd.Error)
	}
	var idleOut struct {
		Started bool            `json:"started"`
		Queued  []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(idleAdd.Result, &idleOut); err != nil {
		t.Fatalf("unmarshal idleAdd: %v", err)
	}
	if !idleOut.Started || len(idleOut.Queued) != 0 {
		t.Fatalf("expected immediate start on idle session, got %+v", idleOut)
	}
}

func TestSessionQueueSteerAndCancelPreservesQueue(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	newResp := client.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn.
	client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	_ = client.nextMsg() // before-disconnect

	// Queue two messages: steer the first, cancel the turn, verify the second remains queued.
	add1 := client.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"text":      "steer now",
		"prompt":    []map[string]any{{"type": "text", "text": "steer now"}},
	})
	var add1Out struct {
		Item QueuedMessage `json:"item"`
	}
	if err := json.Unmarshal(add1.Result, &add1Out); err != nil {
		t.Fatalf("unmarshal add1: %v", err)
	}
	add2 := client.call("bridge/session/queue/add", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"text":      "keep after cancel",
		"prompt":    []map[string]any{{"type": "text", "text": "keep after cancel"}},
	})
	if add2.Error != nil {
		t.Fatalf("add2 error: %+v", add2.Error)
	}

	observer := connectBridgeWS(t, b)
	_ = observer.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})

	steerResp := client.call("bridge/session/queue/steer", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"id":        add1Out.Item.ID,
	})
	if steerResp.Error != nil {
		t.Fatalf("queue/steer error: %+v", steerResp.Error)
	}

	var gotSteeredReply bool
	for range 12 {
		msg := observer.nextMsg()
		if msg.Method == "session/update" && strings.Contains(string(msg.Params), "echo:steer now") {
			gotSteeredReply = true
			break
		}
	}
	if !gotSteeredReply {
		t.Fatal("expected steered prompt reply while held turn was still open")
	}

	// Held turn is still active because activePrompts > 0 even after steer prompt returned!
	attachMid := client.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	var midOut struct {
		ActiveTurn bool            `json:"activeTurn"`
		Queued     []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(attachMid.Result, &midOut); err != nil {
		t.Fatalf("unmarshal attachMid: %v", err)
	}
	if !midOut.ActiveTurn || len(midOut.Queued) != 1 || midOut.Queued[0].Text != "keep after cancel" {
		t.Fatalf("expected activeTurn=true and 1 remaining queued message, got %+v", midOut)
	}

	// Cancel the held turn; remaining queued message must stay queued (not auto-drained).
	cancelResp := client.call("session/cancel", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if cancelResp.Error != nil {
		t.Fatalf("session/cancel error: %+v", cancelResp.Error)
	}
	_ = client.call("session/set_mode", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"modeId":    "release",
	})

	attachAfter := client.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	var afterOut struct {
		ActiveTurn bool            `json:"activeTurn"`
		Queued     []QueuedMessage `json:"queued"`
	}
	if err := json.Unmarshal(attachAfter.Result, &afterOut); err != nil {
		t.Fatalf("unmarshal attachAfter: %v", err)
	}
	if afterOut.ActiveTurn || len(afterOut.Queued) != 1 || afterOut.Queued[0].Text != "keep after cancel" {
		t.Fatalf("expected activeTurn=false and queued message preserved after cancel, got %+v", afterOut)
	}
}

func TestSessionQueueFlushCoalescesAllOnFinish(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	newResp := client.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn and wait for its first update.
	holdID := client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	_ = client.nextMsg() // before-disconnect

	// Queue three follow-up messages while the turn is active.
	for _, entry := range []struct {
		text   string
		images []map[string]any
	}{
		{text: "first queued"},
		{text: "second queued", images: []map[string]any{{"data": "AA==", "mimeType": "image/png"}}},
		{text: "third queued"},
	} {
		params := map[string]any{
			"agentId":   "agy",
			"sessionId": newOut.SessionID,
			"text":      entry.text,
			"prompt":    []map[string]any{{"type": "text", "text": entry.text}},
		}
		if len(entry.images) > 0 {
			params["images"] = entry.images
		}
		resp := client.call("bridge/session/queue/add", params)
		if resp.Error != nil {
			t.Fatalf("queue/add %q error: %+v", entry.text, resp.Error)
		}
	}

	// Release the held turn; all three queued messages must flush together in one turn.
	relResp := client.call("session/set_mode", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"modeId":    "release",
	})
	if relResp.Error != nil {
		t.Fatalf("release error: %+v", relResp.Error)
	}

	var (
		gotHoldResp  bool
		gotEmptyQ    bool
		startedCount int
		startedText  string
		startedImgs  int
		gotReply     bool
		gotTurnEnded bool
	)
	for range 20 {
		msg := client.nextMsg()
		switch {
		case string(msg.ID) == `"`+holdID+`"`:
			gotHoldResp = true
		case msg.Method == "bridge/session/queue/changed":
			var q struct {
				Queued []QueuedMessage `json:"queued"`
			}
			if err := json.Unmarshal(msg.Params, &q); err == nil && len(q.Queued) == 0 {
				gotEmptyQ = true
			}
		case msg.Method == "bridge/session/prompt/started":
			startedCount++
			var p struct {
				Text   string        `json:"text"`
				Images []QueuedImage `json:"images"`
			}
			if err := json.Unmarshal(msg.Params, &p); err != nil {
				t.Fatalf("unmarshal prompt/started: %v", err)
			}
			startedText = p.Text
			startedImgs = len(p.Images)
		case msg.Method == "session/update" && strings.Contains(string(msg.Params), `echo:first queued\nsecond queued\nthird queued`):
			gotReply = true
		case msg.Method == "bridge/session/turn/ended":
			gotTurnEnded = true
		}
		if gotHoldResp && gotEmptyQ && startedCount > 0 && gotReply && gotTurnEnded {
			break
		}
	}
	if !gotHoldResp || !gotEmptyQ || startedCount != 1 || !gotReply || !gotTurnEnded {
		t.Fatalf("coalesced drain incomplete: hold=%v emptyQ=%v started=%d reply=%v ended=%v",
			gotHoldResp, gotEmptyQ, startedCount, gotReply, gotTurnEnded)
	}
	if startedText != "first queued\nsecond queued\nthird queued" || startedImgs != 1 {
		t.Fatalf("unexpected coalesced prompt/started: text=%q images=%d", startedText, startedImgs)
	}
}

func TestCoalesceQueuedMessagesPreservesAttachments(t *testing.T) {
	src := "foo.ts"
	merged := coalesceQueuedMessages([]QueuedMessage{
		{
			ID:              "q-1",
			Text:            "one",
			Images:          []QueuedImage{{Data: "AA==", MimeType: "image/png"}},
			TextAttachments: []QueuedTextAttachment{{Name: "a.txt", Text: "alpha", Source: &src}},
			Prompt: []jsontext.Value{
				jsontext.Value(`{"type":"text","text":"one"}`),
				jsontext.Value(`{"type":"image","data":"AA==","mimeType":"image/png"}`),
			},
			CreatedAt: 100,
		},
		{
			ID:     "q-2",
			Text:   "two",
			Prompt: []jsontext.Value{jsontext.Value(`{"type":"text","text":"two"}`)},
		},
		{
			ID:     "q-3",
			Text:   "three",
			Prompt: []jsontext.Value{jsontext.Value(`{"type":"text","text":"three"}`)},
		},
	})
	if merged.ID != "q-1" || merged.CreatedAt != 100 {
		t.Fatalf("unexpected metadata: %+v", merged)
	}
	if merged.Text != "one\ntwo\nthree" {
		t.Fatalf("unexpected merged text: %q", merged.Text)
	}
	if len(merged.Images) != 1 || len(merged.TextAttachments) != 1 {
		t.Fatalf("unexpected attachments: images=%d textAtts=%d", len(merged.Images), len(merged.TextAttachments))
	}
	// Block 0 ("one") is followed by an image block, so blocks 2 ("two") and 3 ("three") coalesce into one text block.
	if len(merged.Prompt) != 3 {
		t.Fatalf("expected 3 prompt blocks, got %d: %v", len(merged.Prompt), merged.Prompt)
	}
	if got, ok := extractPlainTextBlock(merged.Prompt[2]); !ok || got != "two\nthree" {
		t.Fatalf("expected merged trailing text block %q, got %q (ok=%v)", "two\nthree", got, ok)
	}
}

func TestDirectSessionPromptBroadcastsTurnEnded(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client1 := connectBridgeWS(t, b)
	client2 := connectBridgeWS(t, b)

	newResp := client1.call("session/new", map[string]any{"agentId": "agy"})
	if newResp.Error != nil {
		t.Fatalf("session/new error: %+v", newResp.Error)
	}
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	attachResp := client2.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if attachResp.Error != nil {
		t.Fatalf("attach error: %+v", attachResp.Error)
	}

	promptResp := client1.call("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hello direct"}},
	})
	if promptResp.Error != nil {
		t.Fatalf("session/prompt error: %+v", promptResp.Error)
	}

	var gotTurnEnded bool
	for range 10 {
		msg := client2.nextMsg()
		if msg.Method == "bridge/session/turn/ended" {
			gotTurnEnded = true
			break
		}
	}
	if !gotTurnEnded {
		t.Fatalf("expected subscribed client2 to receive bridge/session/turn/ended on direct session/prompt completion")
	}
}
