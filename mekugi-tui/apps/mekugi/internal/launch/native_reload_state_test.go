package launch

import (
	"bytes"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"image"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func reloadKeys(c *nativeClient, keys ...string) {
	for _, key := range keys {
		c.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key})
	}
}

func TestReloadEditableDraft(t *testing.T) {
	home := t.TempDir()
	t.Setenv("TMPDIR", home)
	var data bytes.Buffer
	if err := png.Encode(&data, image.NewRGBA(image.Rect(0, 0, 2, 3))); err != nil {
		t.Fatal(err)
	}
	userPath := filepath.Join(home, "original.png")
	if err := os.WriteFile(userPath, data.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
	owned, err := snapshotNativeImage(t.Context(), userPath)
	if err != nil {
		t.Fatal(err)
	}

	before := newNativeParitySnapshot(t)
	c := &before.client
	c.accept(before.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" }))
	run := nativeClientRuntime{ctx: before.ctx, active: c}
	run.start(c, io.Discard)
	c.ownedImages[owned] = true
	editor := c.editor("main")
	editor.Insert("  你好\nliteral [Image 1] ")
	editor.InsertImage(owned)
	editor.Insert(" ")
	editor.InsertImage(userPath)
	editor.Insert(" ")
	for _, act := range []composer.Action{
		{Kind: composer.CompleteFileAction, Text: "@note", Path: "/tmp/ws/note"},
		{Kind: composer.CompleteSkillAction, Text: "help", Path: "/tmp/ws/SKILL.md"},
	} {
		act.Start, act.End = editor.Cursor(), editor.Cursor()
		if _, err := editor.Apply(act); err != nil {
			t.Fatal(err)
		}
	}
	if err := editor.InsertSelection("text", "chosen lines", "", nil); err != nil {
		t.Fatal(err)
	}
	editor.Insert("끝  ")
	editor.AnswerSelections = "transient answer"
	editor.Attachments = []string{"submission snapshot"}
	c.editor("prompt:p:q:r").Insert("private prompt")
	c.renderer.terminal.Prompts.Secret.Insert("private secret")
	want := editor.Editable()
	want.CursorBack = len(want.Text) - want.Images[0].Start
	if _, err := editor.Apply(composer.Action{Kind: composer.MoveAction, Start: want.Cursor()}); err != nil {
		t.Fatal(err)
	}
	c.clipboardPending = true
	reloadKeys(c, "\x02", "R")
	if c.quit {
		t.Fatal("reload discarded a pending clipboard image")
	}
	c.clipboardPending = false
	reloadKeys(c, "\x02", "R")
	run.close()
	if _, err := os.Stat(owned); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("old temporary image: %v", err)
	}
	path, err := c.reload.save()
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(path)
	if err != nil || bytes.Contains(raw, []byte("private")) || bytes.Contains(raw, []byte("transient")) || bytes.Contains(raw, []byte("submission snapshot")) {
		t.Fatalf("handoff retained private or submitted contents: %v", err)
	}
	t.Setenv(reloadStateEnv, path)
	state := takeReloadState()
	if state.warning != "" {
		t.Fatal(state.warning)
	}
	if _, ok := os.LookupEnv(reloadStateEnv); ok {
		t.Fatal("replacement kept the reload variable")
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("handoff not consumed: %v", err)
	}

	after := newNativeParitySnapshot(t)
	next := &after.client
	next.ownedImages = make(map[string]bool)
	state.install(after.ctx, next, after.conn)
	if state.warning != "" {
		t.Fatal(state.warning)
	}
	next.accept(after.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" }))
	editor = next.editor("main")
	if len(editor.Images) != 2 {
		t.Fatalf("restored images = %v", editor.Images)
	}
	copied := editor.Images[0].Path
	want.Images[0].Path = copied
	if !reflect.DeepEqual(editor.Draft, want) {
		t.Fatalf("draft after reload: %#v, want %#v", editor.Draft, want)
	}
	if received, err := os.ReadFile(copied); err != nil || !bytes.Equal(received, data.Bytes()) {
		t.Fatalf("missing copied image: %v", err)
	}
	reloadKeys(next, "X", "\r")
	for _, call := range next.calls {
		if call.operation.Composer != nil {
			after.send(call.operation)
		}
	}
	after.server.mu.Lock()
	starts := after.server.params["turn/start"]
	after.server.mu.Unlock()
	if len(starts) != 1 {
		t.Fatalf("expected one explicit submission, got %d", len(starts))
	}
	for _, part := range []string{"literal [Image 1] X", copied, userPath, "@note", "$help", "/tmp/ws/SKILL.md", "chosen lines"} {
		if !bytes.Contains(starts[0], []byte(part)) {
			t.Errorf("submission missing %q: %s", part, starts[0])
		}
	}
	end := nativeClientRuntime{ctx: after.ctx, active: next}
	end.start(next, io.Discard)
	end.close()
	if _, err := os.Stat(copied); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("restored temporary image: %v", err)
	}
	if received, err := os.ReadFile(userPath); err != nil || !bytes.Equal(received, data.Bytes()) {
		t.Fatalf("original image changed: %v", err)
	}
}

func TestReloadRefusedAndUnknownInput(t *testing.T) {
	for _, unknown := range []bool{false, true} {
		f := newNativeParitySnapshot(t)
		c := &f.client
		c.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" }))
		run := nativeClientRuntime{ctx: f.ctx, active: c}
		run.start(c, io.Discard)
		c.editor("main").Insert("unsettled")
		reloadKeys(c, "\r")
		if unknown {
			// This mutation left the local queue and lost its response.
			for i, call := range c.calls {
				if call.operation.Composer != nil {
					c.requests[nativeInputCall] = call
					call.err = io.ErrUnexpectedEOF
					c.calls = append(c.calls[:i], c.calls[i+1:]...)
					break
				}
			}
		}
		c.editor("main").Insert("new draft")
		reloadKeys(c, "\x02", "R")
		run.close()
		got := c.reload.MainDraft.Text
		if unknown {
			if got != "new draft" || len(c.unknown) != 1 || c.unknown[0].Text != "unsettled" {
				t.Fatalf("uncertain send restored: %q %v", got, c.unknown)
			}
		} else if got != "unsettled\nnew draft" || len(c.unknown) != 0 {
			t.Fatalf("refused input missing: %q %v", got, c.unknown)
		}
	}
}

func TestReloadWaitsForTakenDraft(t *testing.T) {
	for name, key := range map[string]string{"interrupt": "\x03", "edit": "\x1b[1;3A"} {
		t.Run(name, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			queued := map[string]any{"id": "q", "kind": "message", "input": []map[string]string{{"type": "text", "text": "waiting"}}}
			f.server.mu.Lock()
			f.server.queueData = []map[string]any{queued}
			f.server.overrides["thread/queue/take"] = func(jsontext.Value) any {
				return map[string]any{"data": []any{queued}}
			}
			f.server.overrides["turn/interrupt"] = func(jsontext.Value) any {
				return mockRPCError("interrupt rejected after take")
			}
			f.server.mu.Unlock()
			f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"active","status":"inProgress"}}`)
			f.notify("thread/queue/changed", `{"threadId":"thr-main"}`)
			c := &f.client
			c.accept(f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Facts.Busy && len(ev.Frame.View.Pending.Queued) == 1
			}))
			run := nativeClientRuntime{ctx: f.ctx, active: c, messages: make(chan nativeClientMessage), results: make(chan *nativeClientCall, nativeCallLanes)}
			run.start(c, io.Discard)
			defer c.retire()
			reloadKeys(c, key)
			run.schedule()
			// Deliver the RPC result before the publication. Even a rejected
			// interrupt hands the removed queue entry back to the editor.
			var transfer *nativeClientCall
			for transfer == nil {
				select {
				case call := <-run.results:
					if call.operation.Interrupt != nil || call.operation.Composer != nil {
						transfer = call
					}
				case <-f.ctx.Done():
					t.Fatal("no waiting draft request")
				}
			}
			reloadKeys(c, "\x02", "R")
			if c.quit {
				t.Fatal("reloaded during a waiting draft transfer")
			}
			transfer.complete = true
			run.settle()
			reloadKeys(c, "\x02", "R")
			if c.quit {
				t.Fatal("reloaded before receiving the removed draft")
			}
			for c.request(nativeCallLane(transfer.operation)) != nil || c.editor("main").Text == "" {
				select {
				case message := <-run.messages:
					if err := run.deliver(message); err != nil {
						t.Fatal(err)
					}
					run.settle()
				case <-f.ctx.Done():
					t.Fatal("removed draft did not reach the editor")
				}
			}
			reloadKeys(c, "\x02", "R")
			run.close()
			if c.reload == nil || c.reload.MainDraft.Text != "waiting" {
				t.Fatal("reload failed to transfer the restored waiting draft")
			}
		})
	}
}

func TestReloadWhileOneOffCloses(t *testing.T) {
	t.Setenv("TMPDIR", t.TempDir())
	f := newNativeParitySnapshot(t)
	c := &f.client
	c.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" }))
	c.editor("main").Insert("parked")
	f.send(sessionapi.NativeOperation{Command: new("/oneoff check")})
	c.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Input.ID == "thr-side" }))
	reloadKeys(c, "\x03")
	for _, call := range c.calls {
		if call.operation.Side != nil {
			f.send(call.operation)
		}
	}
	// The close has been acknowledged, but the terminal still displays
	// One-off when the user presses reload.
	reloadKeys(c, "\x02", "R")
	c.reload.capture(c)
	path, err := c.reload.save()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(reloadStateEnv, path)
	state := takeReloadState()
	if state.MainDraft.Text != "parked" || state.Input != "thr-main" || state.Displayed != "thr-main" || state.Side != "" {
		t.Fatalf("reload after One-off close: %+v", state)
	}
}

func TestReloadAfterExternalSkillDeletion(t *testing.T) {
	t.Setenv("TMPDIR", t.TempDir())
	t.Setenv("EDITOR", "sed -i.orig '1d'")
	f := newNativeParitySnapshot(t)
	c := &f.client
	f.send(sessionapi.NativeOperation{Command: new("/oneoff check")})
	side := c.editor("side:thr-side")
	for range 2 {
		at := side.Cursor()
		if _, err := side.Apply(composer.Action{Kind: composer.CompleteSkillAction, Text: "review", Path: "review/SKILL.md", Start: at, End: at}); err != nil {
			t.Fatal(err)
		}
		side.Insert("\n")
	}
	c.editor("main").Insert("parked")
	c.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Input.ID == "thr-side" }))
	run := nativeClientRuntime{ctx: f.ctx, active: c, messages: make(chan nativeClientMessage), results: make(chan *nativeClientCall, nativeCallLanes)}
	run.start(c, io.Discard)
	defer c.retire()
	reloadKeys(c, "\x07")
	if c.handoff == nil {
		t.Fatal("Ctrl-G did not open the editor")
	}
	stdin, err := os.Open(os.DevNull)
	if err != nil {
		t.Fatal(err)
	}
	defer stdin.Close()
	if err := c.external(f.ctx, stdin, os.Stderr, c.handoff, &run); err != nil {
		t.Fatal(err)
	}
	if side.Text != "$review \n" {
		t.Fatalf("Ctrl-G left %q in One-off: %s", side.Text, c.notice)
	}
	reloadKeys(c, "\x02", "R")
	run.close()
	path, err := c.reload.save()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(reloadStateEnv, path)
	got := takeReloadState()
	want := composer.Draft{Text: "$review \n", Skills: []composer.Token{{Start: 0, End: 7, Name: "review", Path: "review/SKILL.md"}}}
	if got.MainDraft.Text != "parked" || !reflect.DeepEqual(got.SideDraft, want) {
		t.Fatalf("reload after Ctrl-G: %+v", got)
	}
}

func TestReloadPrintsUnserializableDrafts(t *testing.T) {
	t.Setenv("TMPDIR", t.TempDir())
	f := newNativeParitySnapshot(t)
	c := &f.client
	f.send(sessionapi.NativeOperation{Command: new("/oneoff check")})
	c.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Input.ID == "thr-side" }))
	c.editor("main").Insert("parked")
	reloadKeys(c, "\x02", "R")
	// A late edit with invalid metadata must fail while the old terminal
	// can still return both texts, before exec discards the only copy.
	side := c.editor("side:thr-side")
	side.Insert("work")
	side.CursorBack = len(side.Text) + 1
	c.reload.capture(c)
	if _, err := c.reload.save(); err == nil {
		t.Fatal("wrote an invalid editor to the handoff")
	}
	var out strings.Builder
	c.reload.printRemaining(&out)
	if !strings.Contains(out.String(), "parked") || !strings.Contains(out.String(), "work") {
		t.Fatalf("lost drafts on invalid capture: %q", out.String())
	}
}

func TestReloadPrivateSingleUseFile(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("TMPDIR", dir)
	foreign := filepath.Join(dir, reloadFilePrefix()+"123")
	if err := os.WriteFile(foreign, []byte("not a handoff"), 0o600); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(dir, reloadFilePrefix()+"456")
	if err := os.Symlink(foreign, link); err != nil {
		t.Fatal(err)
	}
	state := reloadState{Workspace: dir, Main: "a", Input: "a", Displayed: "a", MainDraft: composer.Draft{Text: "local"}}
	unsafe, err := state.save()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(unsafe, 0o644); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{foreign, link, unsafe, filepath.Join(dir, reloadFilePrefix()+"missing")} {
		t.Setenv(reloadStateEnv, path)
		got := takeReloadState()
		if got.warning == "" || got.MainDraft.Text != "" {
			t.Fatalf("unsafe or missing state at %q accepted", path)
		}
		if _, ok := os.LookupEnv(reloadStateEnv); ok {
			t.Fatal("invalid path retained in environment")
		}
	}
	for _, path := range []string{foreign, link, unsafe} {
		if _, err := os.Lstat(path); err != nil {
			t.Fatalf("unrelated file removed: %v", err)
		}
	}
	for _, d := range []composer.Draft{
		{Text: "hi", CursorBack: -1},
		{Text: "你", CursorBack: 1},
		{Text: "a", Files: []composer.Token{{Start: -1, End: 1}}},
		{Text: "a", Images: []composer.Token{{Start: 0, End: 2}}},
		{Text: "你好", Selections: []composer.Token{{Start: 0, End: 2}}},
		{Text: "text", Files: []composer.Token{{Start: 0, End: 3}}, Skills: []composer.Token{{Start: 2, End: 4}}},
		{Text: "[Image 1]", CursorBack: 3, Images: []composer.Token{{Start: 0, End: 9, Path: foreign}}},
	} {
		bad := state
		bad.MainDraft = d
		path, err := bad.save()
		if err != nil {
			t.Fatal(err)
		}
		t.Setenv(reloadStateEnv, path)
		if got := takeReloadState(); got.warning == "" || got.MainDraft.Text != "" {
			t.Errorf("malformed editor accepted: %+v", d)
		}
		if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
			t.Fatal("recognized malformed file was not consumed")
		}
	}
	if state.attachment("other") != nil || state.warning == "" || state.MainDraft.Text != "" {
		t.Fatal("reused a different resume's draft")
	}
}

func TestReloadFailurePrintsDraftsOnce(t *testing.T) {
	for _, reason := range []string{"write", "exec", "lookup"} {
		t.Run(reason, func(t *testing.T) {
			dir := t.TempDir()
			exe := filepath.Join(dir, "unavailable")
			if reason != "lookup" {
				if err := os.WriteFile(exe, []byte("invalid executable"), 0o700); err != nil {
					t.Fatal(err)
				}
			}
			tmp := filepath.Join(dir, "state")
			if reason != "write" {
				if err := os.Mkdir(tmp, 0o700); err != nil {
					t.Fatal(err)
				}
			}
			t.Setenv("TMPDIR", tmp)
			reload := nativeReload{argv: []string{exe, "codex", "resume", "a"}, state: &reloadState{Main: "a", Side: "b", MainDraft: composer.Draft{Text: "parked main\x1b[2J"}, SideDraft: composer.Draft{Text: "parked side"}}}
			var printed strings.Builder
			err := reload.exec(&printed)
			if err == nil || !strings.Contains(err.Error(), "resume a") {
				t.Fatalf("missing resume on %s failure: %v", reason, err)
			}
			if text := printed.String(); strings.Count(text, "parked main") != 1 || strings.Count(text, "parked side") != 1 || strings.Contains(text, "\x1b") {
				t.Fatalf("fallback: %q", text)
			}
			if files, err := filepath.Glob(filepath.Join(tmp, "*")); err != nil || len(files) > 0 {
				t.Fatalf("leaked handoff: %v %v", files, err)
			}
		})
	}
}

func TestReloadSideAdmission(t *testing.T) {
	for _, what := range []string{"gone", "wrong thread", "wrong workspace", "no boundary", "missing boundary"} {
		t.Run(what, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			view := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" }).Frame.View
			state := &reloadState{Workspace: view.Info.Workspace, Main: view.Main.ID, Side: "side", SideFirstTurn: "first", Input: "side", Displayed: "side", MainDraft: composer.Draft{Text: "main"}, SideDraft: composer.Draft{Text: "one-off"}}
			if what == "no boundary" {
				state.SideFirstTurn = ""
			}
			f.server.mu.Lock()
			f.server.overrides["thread/resume"] = func(raw jsontext.Value) any {
				var args struct {
					ID string `json:"threadId"`
				}
				if err := json.Unmarshal(raw, &args); err != nil {
					return mockRPCError(err.Error())
				}
				if args.ID == "thr-main" {
					if what == "wrong workspace" {
						return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/new"}}`)
					}
					return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws"}}`)
				}
				switch what {
				case "gone":
					return mockRPCError("missing side")
				case "wrong thread":
					return jsontext.Value(`{"thread":{"id":"other"}}`)
				default:
					return jsontext.Value(`{"thread":{"id":"side","threadSource":"mekugi_side","turns":[{"id":"inherited","items":[{"type":"agentMessage","id":"m","text":"inherited answer"}]}]}}`)
				}
			}
			f.server.mu.Unlock()
			opts := f.conn.opts
			opts.resume = state.Main
			conn, err := newDirectNativeConnection(f.ctx, opts, state.attachment(opts.resume))
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			state.install(f.ctx, &f.client, conn)
			ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
			f.client.accept(ev)
			var output strings.Builder
			state.printRemaining(&output)
			switch what {
			case "gone", "wrong thread":
				if ev.Frame.View.Displayed.ID != "thr-main" || f.client.editor("main").Text != "main" || !strings.Contains(output.String(), "one-off") || state.warning == "" {
					t.Fatalf("side failure blocked Main or lost draft: %q, %s", output.String(), state.warning)
				}
			case "wrong workspace":
				if state.warning == "" || output.Len() != 0 || f.client.editor("main").Text != "" || ev.Frame.View.Side != nil {
					t.Fatal("replayed drafts across workspaces")
				}
				f.server.mu.Lock()
				defer f.server.mu.Unlock()
				if len(f.server.params["thread/resume"]) != 1 {
					t.Fatal("tried to resume side before matching Main")
				}
			default:
				if ev.Frame.View.Displayed.ID != "side" || len(ev.Frame.Agents.Entries) != 0 || f.client.editor("side:side").Text != "one-off" {
					t.Fatal("unconfirmed boundary exposed inherited history or lost side draft")
				}
			}
		})
	}
}

func TestReloadDelegateSelection(t *testing.T) {
	for _, which := range []string{"retained", "missing", "returned to Main"} {
		t.Run(which, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			// Main publishes before the asynchronous family lookup completes.
			early := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
			early.Frame.Family = nil
			state := reloadState{Main: "thr-main", Input: "thr-main", Workspace: "/tmp/ws", Displayed: "kept"}
			if which == "missing" {
				state.Displayed = "missing"
			}
			state.install(f.ctx, &f.client, f.conn)
			f.client.accept(early)
			if which == "returned to Main" {
				reloadKeys(&f.client, "\x02", "1")
			}
			f.server.mu.Lock()
			f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
				return jsontext.Value(`{"data":[{"id":"thr-main"},{"id":"kept","agentNickname":"current","status":{"type":"notLoaded"},"agentStatus":"completed"}]}`)
			}
			f.server.overrides["thread/read"] = func(jsontext.Value) any {
				return jsontext.Value(`{"thread":{"id":"kept","turns":[{"id":"saved","items":[{"type":"agentMessage","id":"message","text":"Retained answer"}]}]}}`)
			}
			f.server.mu.Unlock()
			f.conn.refreshSubtree(f.ctx, "thr-main")
			ev := f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Family != nil && len(ev.Frame.Family.Threads) == 2 && ev.Frame.Family.Threads[1] == "kept"
			})
			f.client.accept(ev)
			var displayed string
			for _, call := range f.client.calls {
				if display := call.operation.Display; display != nil {
					displayed = display.Thread.ID
					if which != "retained" && displayed != "thr-main" {
						t.Fatalf("stale navigation to %+v", display.Thread)
					}
					f.send(call.operation)
				}
			}
			if which == "retained" {
				if displayed != "kept" {
					t.Fatalf("no request to reopen retained delegate: %q", displayed)
				}
				restored := f.await(func(ev sessionapi.NativeEvent) bool {
					return ev.Frame.View.Displayed.ID == "kept" && len(ev.Frame.Agents.Entries) > 0
				})
				if restored.Frame.View.Displayed.Caller != "/root/current" || restored.Frame.Agents.Entries[0].Text != "Retained answer" {
					t.Fatalf("wrong caller or transcript: %+v", restored.Frame.View.Displayed)
				}
				f.client.accept(restored)
				reloadKeys(&f.client, "\x02", "R")
				f.client.reload.capture(&f.client)
				if f.client.reload.empty() || f.client.reload.Displayed != "kept" {
					t.Fatal("lost delegate-only handoff")
				}
			}
			f.server.mu.Lock()
			defer f.server.mu.Unlock()
			if len(f.server.params["thread/resume"]) != 0 {
				t.Fatal("resumed a stale or unloaded child")
			}
		})
	}
}
