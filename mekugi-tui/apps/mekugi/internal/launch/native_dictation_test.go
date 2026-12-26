package launch

import (
	json "encoding/json/v2"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestUISnapshotNativeDictation(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	c := &f.client
	c.accept(ev)
	editor, target := c.selectedEditor()
	c.dictation = &nativeDictation{thread: ev.Frame.View.Input.ID, editor: editor, revision: target.Revision, attachment: ev.Frame.View.Version.Attachment, ready: true, preview: "Check the weather in London", cancel: func() {}}
	f.assert("dictation", ev, 88, 17)
}

func TestTerminalDictation(t *testing.T) {
	f := newNativeParitySnapshot(t)
	c := &f.client
	c.ctx = f.ctx
	c.runtime = &nativeClientRuntime{active: c, editors: make(map[[2]string]*composer.Editor), messages: make(chan nativeClientMessage, 8)}
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	c.accept(ev)
	c.calls = nil
	// Use a separate private socket so ordinary session RPCs cannot carry audio.
	socket := filepath.Join(shortTempDir(t), "audio.sock")
	listener, err := listenPrivateUnix(socket)
	if err != nil {
		t.Fatal(err)
	}
	f.conn.opts.socket = socket
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != controlapi.DictationPath || r.Header.Get(controlapi.ProtocolHeader) != controlapi.ProtocolVersion {
			t.Error("missing protocol")
			return
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{controlapi.DictationProtocol}})
		if err != nil {
			return
		}
		defer ws.CloseNow()
		_, data, err := ws.Read(f.ctx)
		var target map[string]string
		if err != nil || json.Unmarshal(data, &target) != nil || target["thread"] != ev.Frame.View.Input.ID {
			t.Error("wrong thread")
			return
		}
		_ = controlapi.WriteDictation(f.ctx, ws, controlapi.DictationEvent{Ready: true})
		partial := false
		total := 0
		for {
			_, data, err := ws.Read(f.ctx)
			if err != nil {
				return
			}
			var frame controlapi.DictationFrame
			if json.Unmarshal(data, &frame) != nil {
				t.Error("invalid frame")
				return
			}
			if frame.Stop {
				_ = controlapi.WriteDictation(f.ctx, ws, controlapi.DictationEvent{Done: true, Text: "weather"})
				return
			}
			total += len(frame.Audio)
			if total > controlapi.DictationLimit {
				t.Error("audio exceeded server limit")
				return
			}
			if !partial && len(frame.Audio) == 3200 {
				partial = true
				_ = controlapi.WriteDictation(f.ctx, ws, controlapi.DictationEvent{Text: "wea"})
			}
		}
	})}
	go func() { _ = srv.Serve(listener) }()
	defer srv.Close()
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "ffmpeg"), []byte("#!/bin/sh\nexec /usr/bin/yes x\n"), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)
	t.Setenv("SSH_CONNECTION", "")
	defer func() {
		if c.dictation != nil {
			c.cancelDictation()
		}
		c.workers.Wait()
	}()
	key := func(key string) { c.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key}) }
	deliver := func() {
		t.Helper()
		select {
		case m := <-c.runtime.messages:
			if err := c.runtime.deliver(m); err != nil {
				t.Fatal(err)
			}
		case <-f.ctx.Done():
			t.Fatal("missing dictation update", c.feedback.Text)
		}
	}
	editor, _ := c.selectedEditor()
	editor.InsertText("Check ")
	c.refresh(time.Now())
	for _, stop := range []string{"\x1b", "\r", "auto"} {
		key("\x1b[15~")
		for c.dictation != nil && c.dictation.preview != "wea" {
			deliver()
		}
		if c.dictation == nil || editor.Text != "Check " {
			t.Fatal("missing or committed preview", c.feedback.Text)
		}
		if stop != "auto" {
			key(stop)
		}
		for c.dictation != nil {
			deliver()
		}
		if stop != "\x1b" {
			if editor.Text != "Check weather" {
				t.Fatal(editor.Text, c.feedback.Text)
			}
			key("\x1a")
		}
		if editor.Text != "Check " || len(c.calls) != 0 {
			t.Fatal("lost draft or sent", editor.Text, len(c.calls))
		}
	}
}
