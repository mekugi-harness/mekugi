package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/modelprotocol/attachments"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestDirectNativeSubmitsLargeUserMessagesRawAndProjectsSpilledPath(t *testing.T) {
	tmpRoot := t.TempDir()
	t.Setenv("TMPDIR", tmpRoot)

	socket := filepath.Join(shortTempDir(t), "spill.sock")
	server := startMockNativeAppServer(t, socket)
	type rpcCall struct {
		method   string
		threadID string
		input    []struct {
			Type string `json:"type"`
			Text string `json:"text"`
		}
	}
	var calls []rpcCall
	record := func(method string, params jsontext.Value) {
		var p struct {
			ThreadID string `json:"threadId"`
			Input    []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"input"`
		}
		_ = json.Unmarshal(params, &p)
		calls = append(calls, rpcCall{method: method, threadID: p.ThreadID, input: p.Input})
	}
	server.mu.Lock()
	server.overrides["turn/start"] = func(params jsontext.Value) any {
		record("turn/start", params)
		return map[string]any{"turn": map[string]any{"id": "turn-1", "status": "inProgress"}}
	}
	server.overrides["turn/steer"] = func(params jsontext.Value) any {
		record("turn/steer", params)
		return map[string]any{"turnId": "turn-1"}
	}
	server.overrides["thread/queue/add"] = func(params jsontext.Value) any {
		record("thread/queue/add", params)
		return map[string]any{"id": "q-1"}
	}
	server.mu.Unlock()

	conn, err := openDirectNativeConnection(t.Context(), socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	ready := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.State.Text == "Ready" })
	mainThread := ready.Frame.View.Main.ID

	checkRaw := func(call rpcCall, wantMethod, wantThread, wantPayload string) {
		t.Helper()
		if call.method != wantMethod || call.threadID != wantThread || len(call.input) != 1 || call.input[0].Text != wantPayload {
			t.Fatalf("unexpected call %+v, want %s on %s with raw text", call, wantMethod, wantThread)
		}
		if _, err := os.Stat(filepath.Join(tmpRoot, "mekugi-session-"+wantThread)); !os.IsNotExist(err) {
			t.Fatalf("%s: expected no Go-side session tmp spill dir, stat err=%v", wantMethod, err)
		}
	}

	// 1. Large submit sends raw text over JSON-RPC without Go-side spilling.
	largeSubmit := strings.Repeat("a", 300)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: largeSubmit},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkRaw(calls[0], "turn/start", mainThread, largeSubmit)
	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) > 0 })
	if ev.Frame.Main.Entries[0].Text != largeSubmit {
		t.Fatalf("optimistic entry text = %q, want raw submit", ev.Frame.Main.Entries[0].Text)
	}

	// Native item/started with spilledPath projects compact @path FileToken while item keeps full content.
	spilledFile := filepath.Join(tmpRoot, "mekugi-session-"+mainThread, "user_messages", "msg-deadbeef")
	conn.handleNotification(appserver.Message{
		Method: "item/started",
		Params: jsontext.Value(`{"threadId":"` + mainThread + `","turnId":"turn-1","item":{"type":"userMessage","id":"item-1","content":[{"type":"text","text":"` + largeSubmit + `"}],"spilledPath":"` + spilledFile + `"}}`),
	})
	rec := conn.itemsByID[directItemKey{mainThread, "item-1"}]
	wantMention := attachments.FormatPathReference(spilledFile)
	wantSpan := []activity.TextSpan{{Start: 0, End: len(wantMention), Kind: activity.FileToken}}
	if rec == nil || rec.entry.Text != wantMention || !slices.Equal(rec.entry.Spans, wantSpan) {
		t.Fatalf("spilled item entry = %+v, want %q spans=%+v", rec, wantMention, wantSpan)
	}
	wantPreview := largeSubmit[:spilledPreviewMaxRunes] + "…"
	wantMeta := formatSpilledMeta(largeSubmit)
	if rec.entry.SpilledPreview != wantPreview || rec.entry.SpilledMeta != wantMeta {
		t.Fatalf("spilled preview/meta = (%q, %q), want (%q, %q)", rec.entry.SpilledPreview, rec.entry.SpilledMeta, wantPreview, wantMeta)
	}
	if err := conn.handleOpenDetails(t.Context(), sessionapi.NativeDetailRequest{Source: rec.entry.Seq}); err != nil {
		t.Fatalf("handleOpenDetails(spilled userMessage): %v", err)
	}
	conn.mu.Lock()
	details := conn.details
	conn.mu.Unlock()
	if details == nil || len(details.View.Pages) != 1 {
		t.Fatalf("spilled details pages = %+v, want 1 page", details)
	}
	page := details.View.Pages[0]
	if page.Verb != "Your message" || page.Label != wantMeta || page.Body != largeSubmit {
		t.Fatalf("spilled detail page = %+v, want verb=Your message label=%q full body", page, wantMeta)
	}

	// 2. Large steer, queue, and /oneoff pass raw text untouched.
	conn.mu.Lock()
	conn.activeTurn = "turn-1"
	conn.busy = true
	conn.mu.Unlock()

	largeSteer := strings.Repeat("b", 280)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: largeSteer},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkRaw(calls[1], "turn/steer", mainThread, largeSteer)

	largeQueue := strings.Repeat("c", 290)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.QueueComposer},
			Draft:  composer.Draft{Text: largeQueue},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkRaw(calls[2], "thread/queue/add", mainThread, largeQueue)

	largeOneoff := strings.Repeat("d", 270)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: "/oneoff " + largeOneoff},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkRaw(calls[3], "turn/start", calls[3].threadID, largeOneoff)
	if calls[3].threadID == mainThread {
		t.Fatalf("expected /oneoff to run on forked side thread, got main %q", mainThread)
	}
}

func TestDirectNativeSpilledUserMessageProjectsFileTokenAndExplicitTokens(t *testing.T) {
	const spilledPath = "/tmp/dir with spaces/user_messages/msg-a1b2c3d4"
	wantSpill := attachments.FormatPathReference(spilledPath)
	parts := []directUserMessagePart{
		{
			Type: "text",
			Text: "Inspect @main.go with $review and [Image shot.png]: " + strings.Repeat("x", 300),
			Elements: []binding.InputTextElement{
				{ByteRange: binding.InputByteRange{Start: 8, End: 16}, Placeholder: "@main.go"},
				{ByteRange: binding.InputByteRange{Start: 22, End: 29}, Placeholder: "$review"},
				{ByteRange: binding.InputByteRange{Start: 34, End: 50}, Placeholder: "[Image shot.png]"},
			},
		},
		{Type: "text", Text: "@'notes.md'"},
		{Type: "localImage"},
		{Type: "image"},
		{Type: "skill", Name: "review"},
	}

	got, spans := projectSpilledUserMessage(spilledPath, parts)
	want := wantSpill + " @main.go $review [Image shot.png] @'notes.md' [Image 2]"
	if got != want {
		t.Fatalf("projectSpilledUserMessage = %q, want %q", got, want)
	}
	full, preview, meta := summarizeSpilledUserMessage(parts)
	if !strings.Contains(full, "Inspect @main.go") || !strings.HasSuffix(preview, "…") || len([]rune(preview)) != spilledPreviewMaxRunes+1 {
		t.Fatalf("summarizeSpilledUserMessage = full=%d preview=%q meta=%q", len(full), preview, meta)
	}
	if !strings.Contains(meta, "B · ") && !strings.Contains(meta, "KB · ") {
		t.Fatalf("unexpected spilled meta %q", meta)
	}
	wantKinds := []activity.TokenKind{
		activity.FileToken,
		activity.FileToken,
		activity.SkillToken,
		activity.ImageToken,
		activity.FileToken,
		activity.ImageToken,
	}
	wantTokens := []string{wantSpill, "@main.go", "$review", "[Image shot.png]", "@'notes.md'", "[Image 2]"}
	if len(spans) != len(wantTokens) {
		t.Fatalf("spans len = %d (%+v), want %d", len(spans), spans, len(wantTokens))
	}
	for i, span := range spans {
		if span.Kind != wantKinds[i] || got[span.Start:span.End] != wantTokens[i] {
			t.Fatalf("span[%d] = (%v, %q), want (%v, %q)", i, span.Kind, got[span.Start:span.End], wantKinds[i], wantTokens[i])
		}
	}
}
