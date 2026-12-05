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
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/modelprotocol/attachments"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestDirectNativeSpillsLargeUserMessagesOnSubmitSteerQueueAndOneoff(t *testing.T) {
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

	// 1. Large submit via turn/start spills and projects FileToken in optimistic first entry.
	largeSubmit := strings.Repeat("a", 300)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: largeSubmit},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkSpill := func(call rpcCall, wantMethod, wantThread, wantPayload string) string {
		t.Helper()
		if call.method != wantMethod || call.threadID != wantThread || len(call.input) != 1 {
			t.Fatalf("unexpected call %+v, want %s on %s", call, wantMethod, wantThread)
		}
		ref, err := attachments.ParseReference(call.input[0].Text)
		if err != nil || ref.Path == "" {
			t.Fatalf("%s: expected @path reference, got %q (err=%v)", wantMethod, call.input[0].Text, err)
		}
		wantDir := filepath.Join(tmpRoot, "mekugi-session-"+wantThread, attachments.UserMessagesSubdir)
		if filepath.Dir(ref.Path) != wantDir {
			t.Fatalf("%s: path %q not under %q", wantMethod, ref.Path, wantDir)
		}
		data, err := os.ReadFile(ref.Path)
		if err != nil || string(data) != wantPayload {
			t.Fatalf("%s: spilled file = %q (err=%v)", wantMethod, string(data), err)
		}
		return call.input[0].Text
	}
	firstMention := checkSpill(calls[0], "turn/start", mainThread, largeSubmit)
	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) > 0 })
	entry := ev.Frame.Main.Entries[0]
	wantSpan := []activity.TextSpan{{Start: 0, End: len(firstMention), Kind: activity.FileToken}}
	if entry.Text != firstMention || !slices.Equal(entry.Spans, wantSpan) {
		t.Fatalf("optimistic entry = %q spans=%+v, want %q spans=%+v", entry.Text, entry.Spans, firstMention, wantSpan)
	}

	// Mark turn-1 active so subsequent submits exercise steer and queue.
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
	checkSpill(calls[1], "turn/steer", mainThread, largeSteer)

	largeQueue := strings.Repeat("c", 290)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.QueueComposer},
			Draft:  composer.Draft{Text: largeQueue},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkSpill(calls[2], "thread/queue/add", mainThread, largeQueue)

	// /oneoff spills under the forked side thread's $SESSION_TMP.
	largeOneoff := strings.Repeat("d", 270)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: "/oneoff " + largeOneoff},
		},
	}); err != nil {
		t.Fatal(err)
	}
	checkSpill(calls[3], "turn/start", calls[3].threadID, largeOneoff)
	if calls[3].threadID == mainThread {
		t.Fatalf("expected /oneoff to run on forked side thread, got main %q", mainThread)
	}

	// /btw stays inline because it disables environments.
	largeBTW := strings.Repeat("e", 275)
	if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Composer: &sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: "/btw " + largeBTW},
		},
	}); err != nil {
		t.Fatal(err)
	}
	if calls[4].method != "turn/start" || len(calls[4].input) != 1 || calls[4].input[0].Text != largeBTW {
		t.Fatalf("/btw should stay inline, got %+v", calls[4])
	}
}

func TestDirectNativeUserMessageProjectsFileTokenRange(t *testing.T) {
	const mention = "@/tmp/mekugi-session-thr-1/user_messages/msg-a1b2c3d4"
	raw := `[{"type":"text","text":"` + mention + `","text_elements":[{"byteRange":{"start":0,"end":53},"placeholder":"` + mention + `"}]}]`
	text, spans := extractUserMessage(jsontext.Value(raw))
	want := []activity.TextSpan{{Start: 0, End: len(mention), Kind: activity.FileToken}}
	if text != mention || !slices.Equal(spans, want) {
		t.Fatalf("extractUserMessage = %q, %+v; want %q, %+v", text, spans, mention, want)
	}
}
