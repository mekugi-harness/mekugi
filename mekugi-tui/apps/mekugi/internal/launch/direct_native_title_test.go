package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"io"
	"maps"
	"net/http"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

// Exercise key continuations, the live editor and asynchronous result delivery
// on the same mock socket as the terminal parity snapshots.
type titleTerminal struct {
	*nativeParitySnapshot
	run nativeClientRuntime
}

func newTitleTerminal(t *testing.T, reply any) *titleTerminal {
	t.Helper()
	f := &titleTerminal{nativeParitySnapshot: newNativeParitySnapshot(t)}
	f.server.mu.Lock()
	f.server.overrides["thread/title/suggest"] = func(jsontext.Value) any { return reply }
	f.server.mu.Unlock()
	f.run = nativeClientRuntime{
		ctx: f.ctx, active: &f.client, messages: make(chan nativeClientMessage),
		results: make(chan *nativeClientCall, nativeCallLanes), editors: make(map[[2]string]*composer.Editor),
	}
	f.run.start(&f.client, io.Discard)
	t.Cleanup(f.run.close)
	for f.client.event.Frame.View.Main.ID != "thr-main" {
		f.step()
	}
	return f
}

func (f *titleTerminal) typeKeys(keys string) {
	for i := range len(keys) {
		f.run.decode(keys[i], time.Now())
		f.client.drainInput()
	}
	f.run.schedule()
}

func (f *titleTerminal) step() {
	f.t.Helper()
	select {
	case message := <-f.run.messages:
		if err := f.run.deliver(message); err != nil {
			f.t.Fatal(err)
		}
	case call := <-f.run.results:
		call.complete = true
	case <-f.ctx.Done():
		f.t.Fatalf("terminal stalled on %q", f.client.editor("main").Text)
	}
	f.run.settle()
	f.client.drainInput()
	f.run.schedule()
}

func (f *titleTerminal) settle(keys string) {
	f.t.Helper()
	f.typeKeys(keys)
	for len(f.client.calls) != 0 || f.client.requests != [nativeCallLanes]*nativeClientCall{} {
		f.step()
	}
}

func (f *titleTerminal) checkCalls(suggestions, turns int, name string) {
	f.t.Helper()
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	check := func(method string, count int, params map[string]string) {
		f.t.Helper()
		calls := f.server.params[method]
		if len(calls) != count {
			f.t.Fatalf("got %d %s calls, want %d: %s", len(calls), method, count, calls)
		}
		for _, raw := range calls {
			var got map[string]string
			if err := json.Unmarshal(raw, &got); err != nil || !maps.Equal(got, params) {
				f.t.Fatalf("%s params = %s, want %v (%v)", method, raw, params, err)
			}
		}
	}
	check("thread/title/suggest", suggestions, map[string]string{"threadId": "thr-main"})
	if name == "" {
		check("thread/name/set", 0, nil)
	} else {
		check("thread/name/set", 1, map[string]string{"threadId": "thr-main", "name": name})
	}
	if got := len(f.server.params["turn/start"]); got != turns {
		f.t.Fatalf("turn/start count = %d, want %d", got, turns)
	}
	for _, method := range []string{"turn/steer", "thread/queue/add"} {
		check(method, 0, nil)
	}
	if len(f.client.unknown) != 0 {
		f.t.Fatalf("unexpected unknown submission: %+v", f.client.unknown)
	}
}

func TestUISnapshotNativeTitleSuggestion(t *testing.T) {
	f := newTitleTerminal(t, jsontext.Value(`{"title":"Restore saved drafts","description":"Only the title is editable"}`))
	f.settle("/title \r")
	f.assert("title-suggestion", f.client.event, 84, 11)
}

func TestNativeTitleSuggestion(t *testing.T) {
	for _, entry := range []string{"typed", "menu", "tab"} {
		t.Run(entry, func(t *testing.T) {
			f := newTitleTerminal(t, jsontext.Value(`{"title":"  Fix  样例 #7  ","description":"Never part of the name"}`))
			editor := f.client.editor("main")
			if entry == "typed" {
				f.settle("  /title  ")
			} else {
				f.settle("/tit")
				menu := f.client.renderer.frame.View.Menu
				if menu == nil || len(menu.Choices) != 1 || menu.Choices[0].Name != "/title" || !strings.Contains(menu.Choices[0].Description, "Suggest") {
					t.Fatalf("missing /title completion: %+v", menu)
				}
				if entry == "tab" {
					f.settle("\t")
					if editor.Text != "/title " {
						t.Fatalf("Tab completed to %q", editor.Text)
					}
				}
			}
			f.checkCalls(0, 0, "")
			f.settle("\r")
			f.checkCalls(1, 0, "")
			if editor.Text != "/title Fix  样例 #7" || f.client.event.Frame.View.Info.Title != "Direct Session" {
				t.Fatalf("draft = %q, caption = %q", editor.Text, f.client.event.Frame.View.Info.Title)
			}
			f.settle("\x7f8")
			f.checkCalls(1, 0, "")
			f.settle("\r")
			f.checkCalls(1, 0, "Fix  样例 #8")
			if editor.Text != "" || f.client.event.Frame.View.Info.Title != "Fix  样例 #8" {
				t.Fatalf("saved draft = %q, caption = %q", editor.Text, f.client.event.Frame.View.Info.Title)
			}
		})
	}
}

func TestNativeTitleCancelAndLiteralName(t *testing.T) {
	f := newTitleTerminal(t, jsontext.Value(`{"title":"suggest"}`))
	f.settle("/title\r")
	if got := f.client.editor("main").Text; got != "/title suggest" {
		t.Fatalf("suggestion without a description produced %q", got)
	}
	f.settle("\x03")
	f.checkCalls(1, 0, "")
	if f.client.editor("main").Text != "" || f.client.event.Frame.View.Info.Title != "Direct Session" {
		t.Fatal("cancel did not discard the unsaved suggestion")
	}
	f.settle("/title suggest\r")
	f.checkCalls(1, 0, "suggest")
}

func TestNativeTitleLiteralTokens(t *testing.T) {
	for _, title := range []string{"Run $review-pr", "Inspect @main", "suggest"} {
		f := newTitleTerminal(t, map[string]string{"title": title})
		f.settle("/title\r")
		f.settle("\r")
		f.checkCalls(1, 0, title)
	}
}

func (f *titleTerminal) holdSuggestion() func() {
	f.t.Helper()
	started, release := make(chan struct{}, 1), make(chan struct{})
	f.server.mu.Lock()
	reply := f.server.overrides["thread/title/suggest"]
	f.server.overrides["thread/title/suggest"] = func(raw jsontext.Value) any {
		started <- struct{}{}
		select {
		case <-release:
		case <-f.ctx.Done():
		}
		return reply(raw)
	}
	f.server.mu.Unlock()
	f.typeKeys("/title \r")
	select {
	case <-started:
	case <-f.ctx.Done():
		f.t.Fatal("no title lookup")
	}
	return func() { close(release) }
}

func TestNativeTitleLateReplyKeepsDraft(t *testing.T) {
	for _, tc := range []struct {
		name     string
		reply    any
		feedback string
	}{
		{"suggestion", map[string]string{"title": "too late"}, "editor changed"},
		{"refused", mockRPCError("thread has no user messages to suggest a title from"), "no user messages"},
		{"empty", map[string]string{"title": "  \n "}, "No title was suggested"},
		{"missing", map[string]string{"description": "unusable"}, "No title was suggested"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newTitleTerminal(t, tc.reply)
			release := f.holdSuggestion()
			const newer = "  keep this work  "
			f.typeKeys(newer)
			release()
			f.settle("")
			f.checkCalls(1, 0, "")
			if got := f.client.editor("main").Text; got != newer || f.client.event.Frame.View.Info.Title != "Direct Session" {
				t.Fatalf("reply changed draft or caption: %q / %q", got, f.client.event.Frame.View.Info.Title)
			}
			if rows := strings.Join(f.rows(f.client.event, 110, 14), "\n"); !strings.Contains(rows, tc.feedback) {
				t.Fatalf("missing feedback %q:\n%s", tc.feedback, rows)
			}
		})
	}
}

func TestNativeTitleOneOffOrigin(t *testing.T) {
	f := newTitleTerminal(t, map[string]string{"title": "Another name"})
	f.settle("/oneoff review\r")
	if f.client.event.Frame.View.Input.ID != "thr-side" {
		t.Fatal("One-off did not open")
	}
	release := f.holdSuggestion()
	f.typeKeys("\x021")
	f.notify("thread/name/updated", `{"threadId":"thr-main","threadName":"Another client"}`)
	for f.client.event.Frame.View.Input.ID != "thr-main" || f.client.event.Frame.View.Info.Title != "Another client" {
		f.step()
	}
	f.typeKeys("keep main")
	release()
	f.settle("")
	if f.client.editor("main").Text != "keep main" || f.client.editor("side:thr-side").Text != "/title Another name" || f.client.event.Frame.View.Info.Title != "Another client" {
		t.Fatalf("late suggestion: main %q, side %q, caption %q", f.client.editor("main").Text, f.client.editor("side:thr-side").Text, f.client.event.Frame.View.Info.Title)
	}
	f.client.displayThread(f.client.event.Frame.View.SideThread)
	f.settle("")
	f.settle("\r")
	if f.client.event.Frame.View.Info.Title != "Another name" || f.client.editor("main").Text != "keep main" {
		t.Fatal("confirmation failed to rename Main or changed its draft")
	}
	f.checkCalls(1, 1, "Another name")
}

func TestNativeTitleStaleMain(t *testing.T) {
	f := newTitleTerminal(t, map[string]string{"title": "wrong"})
	original := f.client.event.Target()
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-saved","name":"Saved session","cwd":"/tmp/ws"}}`)
	}
	f.server.mu.Unlock()
	f.settle("/resume Saved session\r")
	if f.client.event.Frame.View.Main.ID != "thr-saved" {
		t.Fatal("failed to switch Main")
	}
	for _, command := range []string{"/title", "/title stale name"} {
		if _, err := f.conn.Send(f.ctx, original, sessionapi.NativeOperation{Command: &command}); err == nil {
			t.Fatalf("%q redirected to the replacement Main", command)
		}
		// A queued key can retain its original input after Main changes.
		stale := sessionapi.NativeComposerInput{
			Intent: sessionpresentation.ComposerIntent{Thread: original.Thread, Operation: sessionpresentation.SubmitComposer},
			Draft:  composer.Draft{Text: command},
		}
		if _, err := f.conn.Send(f.ctx, f.client.event.Target(), sessionapi.NativeOperation{Composer: &stale}); err == nil {
			t.Fatalf("%q accepted from the previous editor", command)
		}
	}
	f.checkCalls(0, 0, "")
}

func TestNativeTitleReloadDuringLookup(t *testing.T) {
	f := newTitleTerminal(t, map[string]string{"title": "late"})
	release := f.holdSuggestion()
	defer release()
	f.typeKeys("parked draft\x02R")
	f.run.close()
	if f.client.reload == nil || f.client.reload.MainDraft.Text != "parked draft" {
		t.Fatal("reload lost the draft typed during a title lookup")
	}
	f.checkCalls(1, 0, "")
}

func TestNativeTitleRejectsAttachment(t *testing.T) {
	f := newTitleTerminal(t, map[string]string{"title": "unused"})
	editor := f.client.editor("main")
	editor.Insert("/title ")
	editor.InsertImage("/tmp/image.png")
	f.client.refresh(time.Now())
	f.settle("\r")
	f.checkCalls(0, 0, "")
	if len(editor.Images) != 1 || !strings.Contains(f.client.feedback.Text, "attachments") {
		t.Fatalf("attachment not returned: %v, %q", editor.Images, f.client.feedback.Text)
	}
}

func TestNativeTitleWithoutMain(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	conn, err := openDirectNativeConnection(t.Context(), socket, "/tmp/ws", nil, nil, "--pick", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Resume != nil })
	_, err = conn.Send(t.Context(), ev.Target(), sessionapi.NativeOperation{Command: new("/title")})
	if failure, ok := errors.AsType[*sessionapi.NativeFailure](err); !ok || failure.Status != http.StatusBadRequest {
		t.Fatalf("lookup without Main: %v", err)
	}
	server.mu.Lock()
	defer server.mu.Unlock()
	if len(server.params["thread/title/suggest"])+len(server.params["thread/name/set"]) != 0 {
		t.Fatal("sent a title request from the startup picker")
	}
}
