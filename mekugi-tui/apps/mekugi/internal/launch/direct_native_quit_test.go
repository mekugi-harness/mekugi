package launch

import (
	"encoding/json/jsontext"
	"errors"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
)

func (f *nativeParitySnapshot) quitKeys(ev sessionapi.NativeEvent, keys string) sessionapi.NativeOperation {
	f.t.Helper()
	f.client.accept(ev)
	f.client.calls = nil
	for _, key := range keys {
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: string(key)})
		f.client.refresh(time.Now())
	}
	if len(f.client.calls) != 1 {
		f.t.Fatalf("keys %q queued %d calls, want one", keys, len(f.client.calls))
	}
	return f.client.calls[0].operation
}

func (f *nativeParitySnapshot) expectCleanExit() {
	f.t.Helper()
	select {
	case err := <-f.conn.errCh:
		if exit, ok := errors.AsType[*sessionapi.NativeExit](err); !ok || exit.Code != 0 {
			f.t.Fatalf("quit result: %v", err)
		}
	case <-f.ctx.Done():
		f.t.Fatal("terminal did not exit")
	}
}

func (f *nativeParitySnapshot) runningDelegate() {
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"thr-main","status":{"type":"idle"}},{"id":"thr-new","status":{"type":"active"}}]}`)
	}
	f.server.overrides["thread/turns/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[{"id":"running","status":"inProgress"}]}`)
	}
}

func failQuitCheck(jsontext.Value) any {
	return &appserver.Error{Code: -32603, Message: "state database read failed"}
}

func TestUISnapshotNativeQuitCheckFailed(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/subtree/list"] = failQuitCheck
	f.server.mu.Unlock()
	f.send(sessionapi.NativeOperation{Command: new("/quit")})
	f.assert("quit-check-failed", f.awaitMenu(sessionpresentation.MenuExit), 74, 14)
}

func TestNativeQuitCheckFailed(t *testing.T) {
	for _, tc := range []struct {
		name, keys, method, stay string
		readOnly                 bool
	}{
		{"quit", "/quit\r", "thread/subtree/list", "\r", false},
		{"Ctrl-C", "\x03", "thread/subtree/list", "\x1b", false},
		{"read-only Ctrl-C", "\x03", "thread/subtree/list", "\r", true},
		{"turns", "/quit\r", "thread/turns/list", "\x03", false},
		{"processes after finding a turn", "\x03", "thread/backgroundTerminals/list", "\r", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
			f.runningDelegate()
			f.server.mu.Lock()
			f.server.overrides[tc.method] = failQuitCheck
			initial := len(f.server.params[tc.method])
			f.server.mu.Unlock()

			for _, keys := range []string{tc.stay, "\t\r"} {
				ev.Frame.View.Admission.ReadOnly = tc.readOnly
				f.send(f.quitKeys(ev, tc.keys))
				prompt := f.awaitMenu(sessionpresentation.MenuExit)
				choices := prompt.Frame.View.Menu.Choices
				if len(choices) != 2 || choices[0].Name != "Stay attached" || choices[1].Name != "Detach" ||
					choices[0].Danger || choices[1].Danger {
					t.Fatalf("unverified exit choices: %+v", choices)
				}
				prompt.Frame.View.Admission.ReadOnly = tc.readOnly
				f.send(f.quitKeys(prompt, keys))
				if keys == tc.stay {
					ev = f.await(func(ev sessionapi.NativeEvent) bool {
						return ev.Frame.View.Menu == nil && ev.Frame.View.Version.Revision > prompt.Frame.View.Version.Revision
					})
				}
			}
			f.expectCleanExit()
			f.server.mu.Lock()
			defer f.server.mu.Unlock()
			if got := len(f.server.params[tc.method]) - initial; got != 2 {
				t.Fatalf("%s called %d times, want one check per exit request", tc.method, got)
			}
			if len(f.server.params["turn/interrupt"]) != 0 || len(f.server.params["thread/backgroundTerminals/terminate"]) != 0 {
				t.Fatalf("stopped work after an incomplete check: %v", f.server.methods)
			}
		})
	}
}

func TestNativeDetachStopsFramesBeforeFlushing(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	f.runningDelegate()
	f.send(f.quitKeys(ev, "/quit\r"))
	menu := f.awaitMenu(sessionpresentation.MenuExit)
	result, err := f.conn.Send(f.ctx, menu.Target(), f.quitKeys(menu, "\r"))
	if err != nil {
		t.Fatal(err)
	}
	// Background work can still emit notifications while the UI drains.
	f.conn.handleServerMessage(appserver.Message{
		Method: "thread/name/updated",
		Params: jsontext.Value(`{"threadId":"thr-main","threadName":"Late title"}`),
	})
	for {
		frame, err := f.conn.Next()
		if err != nil {
			if exit, ok := errors.AsType[*sessionapi.NativeExit](err); !ok || exit.Code != 0 {
				t.Fatalf("detach: %v", err)
			}
			break
		}
		if frame.Frame.View.Version.Revision > result.Version.Revision {
			t.Fatal("received a new frame after detach")
		}
	}
	draft := "parked Main text"
	f.send(sessionapi.NativeOperation{SaveDraft: &draft})
}

func TestNativeQuitRejectsPreviousStop(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	f.runningDelegate()
	f.send(f.quitKeys(ev, "/quit\r"))
	verified := f.awaitMenu(sessionpresentation.MenuExit)
	stop := f.quitKeys(verified, "\t\r")
	f.send(f.quitKeys(verified, "\x1b"))
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Menu == nil })
	f.server.mu.Lock()
	f.server.overrides["thread/subtree/list"] = failQuitCheck
	f.server.mu.Unlock()
	f.send(f.quitKeys(ev, "\x03"))
	failed := f.awaitMenu(sessionpresentation.MenuExit)
	f.send(stop)
	stop.Menu.Menu = failed.Frame.View.Menu.ID
	f.send(stop)
	f.notify("thread/name/updated", `{"threadId":"thr-main","threadName":"Still attached"}`)
	current := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Info.Title == "Still attached" })
	if menu := current.Frame.View.Menu; menu == nil || menu.ID != failed.Frame.View.Menu.ID {
		t.Fatal("stale Stop dismissed the current exit prompt")
	}
	f.send(f.quitKeys(current, "\r"))
	ev = f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Menu == nil })
	f.server.mu.Lock()
	delete(f.server.overrides, "thread/subtree/list")
	delete(f.server.overrides, "thread/turns/list")
	f.server.mu.Unlock()
	f.send(f.quitKeys(ev, "/quit\r"))
	f.expectCleanExit()
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	if len(f.server.params["turn/interrupt"]) != 0 {
		t.Fatal("stale Stop interrupted the delegate")
	}
}
