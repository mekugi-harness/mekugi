package launch

import (
	"io"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/vt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func (f *nativeParitySnapshot) twoRunningProcesses() sessionapi.NativeEvent {
	f.t.Helper()
	f.server.mu.Lock()
	f.server.bgTerminals = []map[string]any{
		{"threadId": "thr-main", "turnId": "finished", "itemId": "one", "processId": "one"},
		{"threadId": "thr-main", "turnId": "finished", "itemId": "two", "processId": "two"},
	}
	f.server.mu.Unlock()
	if err := f.conn.refreshProcesses(f.ctx, "thr-main"); err != nil {
		f.t.Fatal(err)
	}
	return f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Status.Processes == 2 })
}

func TestUISnapshotNativeProcessCountBreathingWhileIdle(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ev := f.twoRunningProcesses()
	now := time.Unix(1700000080, 0)
	const width = 82
	f.client.renderer.terminal.Width, f.client.renderer.terminal.Height = width, 13
	f.client.accept(ev)
	var countRows []string
	for _, phase := range []time.Duration{0, time.Second} {
		at := now.Add(phase)
		if !f.client.advancePresentation(at) {
			t.Fatal("an idle turn stopped the background process animation")
		}
		f.client.refresh(at)
		rendered, err := f.client.renderer.render(f.ctx, io.Discard, at, "0.172.0")
		if err != nil {
			t.Fatal(err)
		}
		for _, row := range rendered.Rows {
			if strings.Contains(row, "2 running processes") {
				countRows = append(countRows, row)
				break
			}
		}
	}
	if len(countRows) != 2 || countRows[0] == countRows[1] {
		t.Fatal("running process count did not change color across the breathing cycle")
	}
	uisnapshot.AssertTerminal(t, "testdata/snapshots/native-parity-process-count-breathing.txt", countRows, width)
}

func TestUISnapshotNativeReconnectPalette(t *testing.T) {
	const (
		width, height = 82, 13
		dark          = "\x1b]10;rgb:ff/ff/ff\a\x1b]11;rgb:15/14/19\a"
		light         = "\x1b]10;rgb:11/22/33\a\x1b]11;rgb:fc/fd/fe\a"
	)
	for _, tc := range []struct {
		theme, env, replies, update string
	}{
		{"terminal", "", "", dark},
		{"dark", "0;15", dark, light},
		{"light", "15;0", light, dark},
	} {
		t.Run(tc.theme, func(t *testing.T) {
			t.Setenv("COLORFGBG", tc.env)
			f := newNativeParitySnapshot(t)
			idle := f.twoRunningProcesses()
			f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-1","startedAt":1700000070}}`)
			active := f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.View.Status.Composer.Running && ev.Frame.View.Status.Processes == 2
			})

			r := nativeClientRuntime{active: &f.client}
			r.active.renderer.terminal.Width, r.active.renderer.terminal.Height = width, height
			screen := vt.NewEmulator(width, height)
			defer screen.Close()
			now := time.Unix(1700000080, 0)
			report := func(replies string) {
				for _, b := range []byte(replies) {
					r.decode(b, now)
				}
				r.active.drainInput()
			}
			status := func(at time.Time) string {
				t.Helper()
				c := r.active
				c.refresh(at)
				if _, err := c.renderer.render(f.ctx, screen, at, "0.172.0"); err != nil {
					t.Fatal(err)
				}
				u := c.renderer.terminal
				if u.Agents.Painter.Theme != u.Transcript.Painter.Theme || u.Agents.Painter.Colors != u.Transcript.Painter.Colors {
					t.Fatal("Main and Agents have different terminal palettes")
				}
				for row := range strings.SplitSeq(screen.Render(), "\n") {
					if strings.Contains(row, "2 running processes") {
						return row
					}
				}
				t.Fatal("missing running process count")
				return ""
			}

			r.active.accept(idle)
			status(now)
			report(tc.replies)
			// Replay the same publication at the same pulse phase on both
			// sides of the reconnect.
			reconnect := func(event sessionapi.NativeEvent, at time.Time) string {
				t.Helper()
				r.active.accept(event)
				before := status(at)
				r.active = r.active.clientForConnection(f.conn)
				r.active.accept(event)
				after := status(at)
				if before != after {
					t.Fatalf("status changed on reconnect:\n%q\n%q", before, after)
				}
				return after
			}
			peak := now.Add(time.Second)
			rows := []string{reconnect(idle, now), reconnect(active, peak)}
			report(tc.update)
			if status(peak) == rows[1] {
				t.Fatal("new color replies after reconnect did not repaint the status")
			}
			uisnapshot.AssertTerminal(t, "testdata/snapshots/native-parity-reconnect-"+tc.theme+".txt", rows, width)
		})
	}
}
