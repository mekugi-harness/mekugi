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

func newTitleTerminal(t *testing.T) *titleTerminal {
	t.Helper()
	f := &titleTerminal{nativeParitySnapshot: newNativeParitySnapshot(t)}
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

func (f *titleTerminal) checkCalls(name string) {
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
	if name == "" {
		check("thread/name/set", 0, nil)
	} else {
		check("thread/name/set", 1, map[string]string{"threadId": "thr-main", "name": name})
	}
	if got := len(f.server.params["turn/start"]); got != 0 {
		f.t.Fatalf("turn/start count = %d, want 0", got)
	}
	for _, method := range []string{"turn/steer", "thread/queue/add"} {
		check(method, 0, nil)
	}
	if len(f.client.unknown) != 0 {
		f.t.Fatalf("unexpected unknown submission: %+v", f.client.unknown)
	}
}

func TestNativeTitleLiteralTokens(t *testing.T) {
	for _, title := range []string{"Run $review-pr", "Inspect @main", "suggest"} {
		f := newTitleTerminal(t)
		f.settle("/title " + title + "\r")
		f.checkCalls(title)
	}
}

func TestNativeTitleStaleMain(t *testing.T) {
	f := newTitleTerminal(t)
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
	f.checkCalls("")
}

func TestNativeTitleRejectsAttachment(t *testing.T) {
	f := newTitleTerminal(t)
	editor := f.client.editor("main")
	editor.Insert("/title ")
	editor.InsertImage("/tmp/image.png")
	f.client.refresh(time.Now())
	f.settle("\r")
	f.checkCalls("")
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
		t.Fatalf("rename without Main: %v", err)
	}
	server.mu.Lock()
	defer server.mu.Unlock()
	if len(server.params["thread/name/set"]) != 0 {
		t.Fatal("sent a title request from the startup picker")
	}
}
