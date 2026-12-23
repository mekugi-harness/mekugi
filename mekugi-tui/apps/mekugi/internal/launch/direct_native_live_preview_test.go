package launch

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/charmbracelet/x/vt"
	"github.com/creack/pty/v2"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
)

func (f *nativeParitySnapshot) livePatch(call string, complete bool, changes ...nativeFileChange) {
	f.t.Helper()
	f.server.send(f.t, map[string]any{
		"jsonrpc": "2.0", "method": "item/fileChange/patchUpdated",
		"params": map[string]any{
			"threadId": "thr-main", "turnId": "turn-live", "itemId": call, "changes": changes, "complete": complete,
		},
	})
}

func (f *nativeParitySnapshot) liveRows(now time.Time) string {
	f.t.Helper()
	rendered, err := f.client.renderer.render(f.ctx, io.Discard, now, "0.172.0")
	if err != nil || len(rendered.Demands) != 0 {
		f.t.Fatalf("could not render the preview: %v, demands %v", err, rendered.Demands)
	}
	return ansi.Strip(strings.Join(rendered.Rows, "\n"))
}

func TestDirectNativeLivePreviewFromCodeModePatchUpdates(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	f := openNativeParitySnapshot(t, startMockNativeAppServer(t, socket), socket, "")
	initial := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Review != nil && len(ev.Frame.Review.Files) != 0
	})
	const baseline = "mode=off\nworkers=2\n"
	workspace := t.TempDir()
	settings := nativeFileChange{Path: filepath.Join(workspace, "settings.ini"), Kind: nativePatchKind{Type: "update"}}
	notes := nativeFileChange{Path: filepath.Join(workspace, "notes.txt"), Kind: nativePatchKind{Type: "add"}}
	if err := os.WriteFile(settings.Path, []byte(baseline), 0o600); err != nil {
		t.Fatal(err)
	}
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"inProgress"}}`)
	const callID = "call-exec"
	offset := 0
	source := func(delta string) {
		t.Helper()
		f.server.send(t, map[string]any{
			"jsonrpc": "2.0", "method": "item/codeMode/inputDelta",
			"params": map[string]any{
				"threadId": "thr-main", "turnId": "turn-live", "callId": callID,
				"offset": offset, "delta": delta,
			},
		})
		offset += len(delta)
	}
	previous := initial.Frame.View.Version.Revision
	now := time.Date(2026, 11, 26, 12, 0, 0, 0, time.UTC)
	renderer := &f.client.renderer
	renderer.terminal.Width, renderer.terminal.Height = 120, 40
	patch := func(changes ...nativeFileChange) string {
		t.Helper()
		f.livePatch(callID, false, changes...)
		ev := f.await(func(ev sessionapi.NativeEvent) bool {
			if ev.Frame.View.Version.Revision <= previous {
				return false
			}
			if len(changes) == 0 {
				return len(ev.Frame.Live) == 0
			}
			return len(ev.Frame.Live) == 1 && len(ev.Frame.Live[0].Files) == len(changes) &&
				ev.Frame.Live[0].Files[len(changes)-1].Diff == changes[len(changes)-1].reviewFile().Diff
		})
		previous = ev.Frame.View.Version.Revision
		if !ev.Frame.Facts.Busy || ev.Frame.Review == nil || ev.Frame.Review.Revision != initial.Frame.Review.Revision || len(ev.Frame.Main.Entries) != 0 {
			t.Fatalf("preview changed the active turn, Saved Diff, or transcript: %+v", ev.Frame)
		}
		data, err := os.ReadFile(settings.Path)
		if err != nil || string(data) != baseline {
			t.Fatalf("workspace file changed during preview: %q, %v", data, err)
		}
		if _, err := os.Stat(notes.Path); !errors.Is(err, os.ErrNotExist) {
			t.Fatalf("provisional addition reached the workspace: %v", err)
		}
		// Allow the existing dock reveal delay to pass without a real-time sleep.
		renderer.update(ev.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, now)
		now = now.Add(time.Second)
		return f.liveRows(now)
	}
	source(fmt.Sprintf(`const path = %q, notePath = %q;
const old = await fs.readFile(path, "utf8"); await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma`, settings.Path, notes.Path))
	settings.Diff = "@@ -1,2 +1,2 @@\n-mode=off\n+mode=ma\n workers=2\n"
	if shown := patch(settings); !strings.Contains(shown, "1│+mode=ma") || !strings.Contains(shown, "2│ workers=2") {
		t.Fatalf("short regex prefix or retained context missing:\n%s", shown)
	}
	source(`nual`)
	settings.Diff = "@@ -1,2 +1,2 @@\n-mode=off\n+mode=manual\n workers=2\n"
	if shown := patch(settings); !strings.Contains(shown, "1│+mode=manual") || !strings.Contains(shown, "2│ workers=2") {
		t.Fatalf("longer regex prefix or retained context missing:\n%s", shown)
	}
	source(`")); await fs.writeFile(notePath, "one\n`)
	notes.Diff = "one\n"
	if shown := patch(settings, notes); !strings.Contains(shown, "1│+mode=manual") || !strings.Contains(shown, "1│+one") {
		t.Fatalf("completed first expression did not remain visible during the next expression:\n%s", shown)
	}
	source(`two\n`)
	notes.Diff = "one\ntwo\n"
	if shown := patch(settings, notes); !strings.Contains(shown, "notes.txt +2 -0") || !strings.Contains(shown, "2│+two") {
		t.Fatalf("growing new file did not show two added lines:\n%s", shown)
	}
	source(`"); await fs.writeFile(path, old);`)
	if shown := patch(notes); !strings.Contains(shown, "LIVE · 1 file") || strings.Contains(shown, "mode=manual") {
		t.Fatalf("replacement patch kept the reverted file:\n%s", shown)
	}
	if shown := patch(); strings.Contains(shown, "LIVE ·") || strings.Contains(shown, "notes.txt") {
		t.Fatalf("withdrawal did not clear the preview before turn settlement:\n%s", shown)
	}
}

func TestDirectNativeLivePreviewIgnoresSourceAndReceipts(t *testing.T) {
	f := newNativeParitySnapshot(t)
	renderer := &f.client.renderer
	renderer.terminal.Width, renderer.terminal.Height = 120, 40
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"inProgress"}}`)
	for i, source := range []string{
		`await tools.exec_command({cmd:"printf checked"})`,
		`await fs.rename("input.new","input")`,
		`await utils.replaceFile("input","before","after")`,
	} {
		f.server.send(t, map[string]any{
			"jsonrpc": "2.0", "method": "item/codeMode/inputDelta",
			"params": map[string]any{
				"threadId": "thr-main", "turnId": "turn-live", "callId": fmt.Sprintf("exec-%d", i),
				"offset": 0, "delta": source,
			},
		})
		if i == 0 {
			f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-live","item":{
				"id":"shell","type":"commandExecution","command":"printf checked","status":"completed","exitCode":0}}`)
		} else {
			f.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn-live","item":{
				"id":"capture-%d","type":"fileChange","status":"completed","changes":[]}}`, i))
		}
		ev := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Main.Entries) == i+1 })
		at := time.Unix(int64(i+100), 0)
		renderer.update(ev.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, at)
		if rows := f.liveRows(at.Add(time.Second)); strings.Contains(rows, "LIVE ·") {
			t.Fatalf("source or receipt opened Live Diff for %s:\n%s", source, rows)
		}
	}
}

func TestDirectNativeLivePreviewHiddenCompletion(t *testing.T) {
	f := newNativeParitySnapshot(t)
	u := f.client.renderer.terminal
	u.Width, u.Height = 120, 40
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"inProgress"}}`)
	f.client.accept(f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Facts.Busy }))
	file := nativeFileChange{Path: "sample.go", Kind: nativePatchKind{Type: "add"}, Diff: "visible draft\n"}
	f.livePatch("call", false, file)
	start := time.Unix(100, 0)
	open := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Live) == 1 })
	f.client.renderer.update(open.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, start)
	at := start.Add(time.Second)
	if rows := f.liveRows(at); !strings.Contains(rows, "visible draft") {
		t.Fatalf("missing preview before hiding Live Diff:\n%s", rows)
	}
	toggle := func(hidden bool) {
		t.Helper()
		f.send(sessionapi.NativeOperation{Command: new("/live")})
		f.client.accept(f.await(func(ev sessionapi.NativeEvent) bool {
			effects := ev.Frame.Effects
			if len(effects) == 0 {
				return false
			}
			p := effects[len(effects)-1].Presentation
			return p != nil && p.LiveHidden == hidden
		}))
		if rows := f.liveRows(at); u.LiveHidden != hidden || strings.Contains(rows, "LIVE ·") {
			t.Fatalf("unexpected live dock after /live (hidden=%t):\n%s", hidden, rows)
		}
	}
	toggle(true)
	f.livePatch("call", true, file)
	f.client.accept(f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Live) == 1 && ev.Frame.Live[0].Complete
	}))
	toggle(false)
}

func TestDirectNativeLivePreviewFollowsDisplayedThread(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	server := startMockNativeAppServer(t, socket)
	ctx := t.Context()
	conn, err := openDirectNativeConnection(ctx, socket, t.TempDir(), nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Main.ID == "thr-main" && ev.Frame.Family != nil
	})

	views := terminalsession.Views{ChildReplySummary: false}
	terminal := views.NewAttachment(diffrender.DarkTheme)
	terminal.Width, terminal.Height = 120, 40
	renderer := nativeClientRenderer{terminal: terminal, views: views}
	now := time.Date(2026, 11, 26, 12, 0, 0, 0, time.UTC)
	paint := func(ev sessionapi.NativeEvent) string {
		t.Helper()
		publishedAt := now
		now = now.Add(time.Second)
		for hydrated := false; ; hydrated = true {
			renderer.update(ev.Frame, conversation.DraftView{}, conversation.PromptDraftView{}, publishedAt)
			rendered, err := renderer.render(ctx, io.Discard, now, "0.172.0")
			if err != nil {
				t.Fatal(err)
			}
			if len(rendered.Demands) == 0 {
				dock := terminal.Shell.Layout.Live
				return ansi.Strip(strings.Join(rendered.Rows[dock.Y:dock.Y+dock.H], "\n"))
			}
			if hydrated {
				t.Fatalf("output demands remained after hydration: %v", rendered.Demands)
			}
			// The attached transcript must finish hydrating before the renderer paints the dock.
			agent := ev.Frame.View.Displayed.ID != ev.Frame.View.Main.ID
			if _, err := conn.Send(ctx, ev.Target(), sessionapi.NativeOperation{
				Output: &sessionapi.NativeOutputDemand{Agent: agent, Demands: rendered.Demands},
			}); err != nil {
				t.Fatal(err)
			}
			ev = awaitDirectEvent(t, conn, func(next sessionapi.NativeEvent) bool {
				output := next.Frame.MainOutput
				if agent {
					output = next.Frame.AgentOutput
				}
				return next.Frame.View.Displayed.ID == ev.Frame.View.Displayed.ID &&
					next.Frame.View.Version.Revision > ev.Frame.View.Version.Revision &&
					len(output) > 0 && output[0].Demand == rendered.Demands[0]
			})
		}
	}
	const sharedCallID = "call-exec"
	edit := func(thread, turn, path, text string, complete bool) sessionapi.NativeEvent {
		t.Helper()
		server.send(t, map[string]any{
			"jsonrpc": "2.0", "method": "item/fileChange/patchUpdated",
			"params": map[string]any{
				"threadId": thread, "turnId": turn,
				"itemId": sharedCallID, "complete": complete,
				"changes": []map[string]any{{
					"path": path, "kind": map[string]string{"type": "update"},
					"diff": "@@ -1 +1 @@\n-old\n+" + text + "\n",
				}},
			},
		})
		return awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			for _, edit := range ev.Frame.Live {
				if edit.Thread == thread && edit.Turn == turn && edit.Complete == complete && len(edit.Files) == 1 && strings.Contains(edit.Files[0].Diff, text) {
					return true
				}
			}
			return false
		})
	}
	display := func(ev sessionapi.NativeEvent, id, caller string) sessionapi.NativeEvent {
		t.Helper()
		if _, err := conn.Send(ctx, ev.Target(), sessionapi.NativeOperation{
			Display: &sessionpresentation.DisplayIntent{Thread: sessionpresentation.Thread{ID: id, Caller: caller}},
		}); err != nil {
			t.Fatal(err)
		}
		return awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.View.Displayed.ID == id
		})
	}

	server.send(t, map[string]any{
		"jsonrpc": "2.0", "method": "turn/started",
		"params": map[string]any{
			"threadId": "thr-main", "turn": map[string]any{"id": "turn-thr-main", "status": "inProgress"},
		},
	})
	for _, tc := range []struct {
		name, kind, diff string
		numbered         bool
		want             []string
	}{
		{
			name: "shell replacements", kind: "update",
			diff: "@@ -1,1 +1,1 @@\n-first old\n+first new\n@@ -1,1 +1,1 @@\n-second old\n+second new\n",
			want: []string{"+2 -2", "+first new", "+second new"},
		},
		{
			name: "apply_patch anchors", kind: "update",
			diff: "@@\n--- old text\n+++ new text\n@@ func example\n-other old\n+other new\n",
			want: []string{"+2 -2", "+++ new text", "+other new"},
		},
		{
			name: "resolved preview", kind: "update", numbered: true,
			diff: "@@ -137 +137 @@\n-old\n+new\n",
			want: []string{"+1 -1", "137│+new"},
		},
		{
			name: "whole file addition", kind: "add", numbered: true,
			diff: "first new line\nsecond new line",
			want: []string{"+2 -0", "1│+first new line", "2│+second new line"},
		},
	} {
		server.send(t, map[string]any{
			"jsonrpc": "2.0", "method": "item/fileChange/patchUpdated",
			"params": map[string]any{
				"threadId": "thr-main", "turnId": "turn-thr-main", "itemId": sharedCallID,
				"changes": []map[string]any{{
					"path": "main.go", "kind": map[string]string{"type": tc.kind}, "diff": tc.diff,
				}},
			},
		})
		event := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			if len(ev.Frame.Live) != 1 || len(ev.Frame.Live[0].Files) != 1 {
				return false
			}
			file := ev.Frame.Live[0].Files[0]
			return file.Diff == tc.diff || tc.kind == "add" && file.BeforePath == ""
		})
		shown := paint(event)
		for _, want := range tc.want {
			if !strings.Contains(shown, want) {
				t.Fatalf("%s: expected %q in live diff:\n%s", tc.name, want, shown)
			}
		}
		if !tc.numbered && strings.Contains(shown, "│+") {
			t.Fatalf("%s: live diff invented source coordinates:\n%s", tc.name, shown)
		}
	}

	main := edit("thr-main", "turn-thr-main", "main.go", "main preview hunk", false)
	if shown := paint(main); !strings.Contains(shown, "1│+main preview hunk") {
		t.Fatalf("Main live diff did not survive resync:\n%s", shown)
	}
	worker := display(main, "thr-worker", "/root/worker")
	if shown := paint(worker); strings.Contains(shown, "main preview hunk") || terminal.Live.Live() != 0 {
		t.Fatalf("selected worker retained Main's live diff:\n%s", shown)
	}
	worker = edit("thr-worker", "turn-thr-worker", "worker.go", "worker preview hunk", false)
	if shown := paint(worker); !strings.Contains(shown, "worker preview hunk") {
		t.Fatalf("selected worker's live diff did not survive resync:\n%s", shown)
	}
	if shown := paint(display(worker, "thr-main", "/root")); !strings.Contains(shown, "worker preview hunk") || !strings.Contains(shown, "main preview hunk") {
		t.Fatalf("Main did not retain both admitted live diffs:\n%s", shown)
	}
	stale := edit("thr-worker", "earlier", "worker.go", "wrong turn", true)
	if shown := paint(stale); strings.Contains(shown, "wrong turn") || !strings.Contains(shown, "worker preview hunk") {
		t.Fatalf("completion from a different turn displaced a live edit:\n%s", shown)
	}
	done := edit("thr-worker", "turn-thr-worker", "worker.go", "worker final hunk", true)
	if shown := paint(done); !strings.Contains(shown, "worker final hunk") || !strings.Contains(shown, "main preview hunk") {
		t.Fatalf("child completion displaced Main's matching call ID:\n%s", shown)
	}
	if shown := paint(done); strings.Contains(shown, "worker") || !strings.Contains(shown, "main preview hunk") {
		t.Fatalf("child completion expired outside its own call:\n%s", shown)
	}
}

func TestDirectNativeLivePreviewPTY(t *testing.T) {
	t.Setenv("CODEX_HOME", shortTempDir(t))
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	t.Setenv("XDG_STATE_HOME", t.TempDir())
	f := newNativeParitySnapshot(t)
	outer, inner, err := pty.Open()
	if err != nil {
		t.Fatal(err)
	}
	defer outer.Close()
	defer inner.Close()
	size := &pty.Winsize{Cols: 120, Rows: 30}
	if err := pty.Setsize(outer, size); err != nil {
		t.Fatal(err)
	}
	screen := vt.NewEmulator(int(size.Cols), int(size.Rows))
	stopReplies := startEmulatorReplies(outer, screen)
	defer stopReplies()
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	done := make(chan error, 1)
	go func() {
		defer close(done)
		done <- f.client.run(ctx, inner, inner)
	}()
	defer func() {
		cancel()
		<-done
	}()
	chunks := readPTYChunks(ctx, outer, 65536, 32)
	var pending synchronizedFrameBuffer
	await := func(label string, visible func(string) bool) string {
		t.Helper()
		for {
			if frame, ok := pending.Next(); ok {
				if _, err := screen.Write(frame); err != nil {
					t.Fatal(err)
				}
				if shown := screen.String(); visible(shown) {
					return shown
				}
				continue
			}
			select {
			case chunk, ok := <-chunks:
				if !ok {
					t.Fatalf("PTY closed before %s:\n%s", label, screen.String())
				}
				pending.Append(chunk)
			case err := <-done:
				t.Fatalf("client exited before %s: %v\n%s", label, err, screen.String())
			case <-ctx.Done():
				t.Fatalf("missing %s: %v\n%s", label, ctx.Err(), screen.String())
			}
		}
	}
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"inProgress"}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-live",
		"item":{"type":"agentMessage","id":"message","text":"Transcript anchor."}}`)
	file := nativeFileChange{Path: "output.txt", Kind: nativePatchKind{Type: "add"}}
	for i := range 72 {
		file.Diff += fmt.Sprintf("source-%02d\n", i)
	}
	f.livePatch("call", false, file)
	await("initial live edit", func(rows string) bool {
		return strings.Contains(rows, "Transcript anchor.") && strings.Contains(rows, "+source-71")
	})
	file.Diff += "growing\n"
	f.livePatch("call", false, file)
	await("new input at the live tip", func(rows string) bool { return strings.Contains(rows, "+growing") })
	if _, err := io.WriteString(outer, "\x02\x1b[5~"); err != nil {
		t.Fatal(err)
	}
	scrolled := await("independent Live Diff scroll", func(rows string) bool {
		return strings.Contains(rows, "Transcript anchor.") && strings.Contains(rows, "+source-") && !strings.Contains(rows, "+growing")
	})
	column := func(rows string) int {
		for line := range strings.SplitSeq(rows, "\n") {
			if before, _, found := strings.Cut(line, "LIVE ·"); found {
				return ansi.StringWidth(before)
			}
		}
		return -1
	}
	before := column(scrolled)
	size.Cols = 100
	if err := pty.Setsize(outer, size); err != nil {
		t.Fatal(err)
	}
	screen.Resize(int(size.Cols), int(size.Rows))
	await("resized dock with pinned scroll", func(rows string) bool {
		return column(rows) >= 0 && column(rows) < before && strings.Contains(rows, "+source-") && !strings.Contains(rows, "+growing")
	})
	if _, err := io.WriteString(outer, "\x02r"); err != nil {
		t.Fatal(err)
	}
	await("follow resumed", func(rows string) bool { return strings.Contains(rows, "+growing") })
	file.Diff += "finished\n"
	f.livePatch("call", true, file)
	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-live","status":"completed"}}`)
	await("completed preview", func(rows string) bool {
		return strings.Contains(rows, "+finished") && strings.Contains(rows, "· preview")
	})
	await("restored transcript", func(rows string) bool {
		return !strings.Contains(rows, "LIVE ·") && !strings.Contains(rows, "+finished") && strings.Contains(rows, "Transcript anchor.")
	})
}
