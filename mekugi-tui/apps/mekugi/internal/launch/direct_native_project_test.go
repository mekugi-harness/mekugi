package launch

import (
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

func TestUISnapshotNativeProjectSwitch(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const settings = "thread/settings/updated"
	panel := func(cwd string, session bool) sessionapi.NativeEvent {
		t.Helper()
		return f.await(func(ev sessionapi.NativeEvent) bool {
			v := ev.Frame.View
			return v.Panel != nil && v.Panel.Session == session && v.Info.Workspace == cwd
		})
	}
	check := func(ev sessionapi.NativeEvent, dir, sources string) {
		t.Helper()
		screen := renderDirectNativeText(t, f, ev, time.Unix(1700000100, 0), 110, 44)
		var directory, agents string
		for line := range strings.SplitSeq(screen, "\n") {
			if strings.Contains(line, "Directory") {
				directory = line
			}
			if strings.Contains(line, "Agents.md") {
				agents = line
			}
		}
		if !strings.Contains(directory, dir) || !strings.HasSuffix(strings.TrimSpace(agents), sources) || (sources == "" && agents != "") {
			t.Fatalf("want directory %q and instruction sources %q:\n%s", dir, sources, screen)
		}
	}
	f.send(sessionapi.NativeOperation{Command: new("/status")})
	open := panel("/tmp/ws", false)
	f.notify(settings, `{"threadId":"thr-main","threadSettings":{"cwd":"/tmp/new"},"instructionSources":["/tmp/new/AGENTS.md"]}`)
	changed := panel("/tmp/new", false)
	if changed.Frame.View.Panel.ID != open.Frame.View.Panel.ID {
		t.Fatal("switch replaced the open panel")
	}
	check(changed, "/tmp/new", "/tmp/new/AGENTS.md")
	f.notify(settings, `{"threadId":"thr-main","threadSettings":{"cwd":"/tmp/empty"},"instructionSources":[]}`)
	check(panel("/tmp/empty", false), "/tmp/empty", "")

	f.send(sessionapi.NativeOperation{Command: new("/session")})
	check(panel("/tmp/empty", true), "/tmp/empty", "")
	f.notify(settings, `{"threadId":"thr-main","threadSettings":{"cwd":"/tmp/latest"},"instructionSources":[]}`)
	overview := panel("/tmp/latest", true)
	check(overview, "/tmp/latest", "")
	f.assert("session-project", overview, 110, 24)
}

func TestDirectNativeOneoffProjectSwitch(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.send(sessionapi.NativeOperation{Command: new("/oneoff inspect")})
	f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Displayed.ID == "thr-side" })
	f.notify("thread/settings/updated", `{"threadId":"thr-main","threadSettings":{"cwd":"/tmp/main"}}`)
	side := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Info.Workspace == "/tmp/main" })
	if side.Frame.View.SourceWorkspace() != "/tmp/ws" {
		t.Fatal("moving Main also moved its One-off")
	}
	f.notify("thread/settings/updated", `{"threadId":"thr-side","threadSettings":{"cwd":"/tmp/side","model":"side-model"}}`)
	moved := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Caption.Model == "side-model" })
	screen := renderDirectNativeText(t, f, moved, time.Unix(1700000100, 0), 120, 16)
	if !strings.Contains(screen, "/tmp/side") || moved.Frame.View.Info.Workspace != "/tmp/main" {
		t.Fatalf("One-off metrics must follow its own project without moving Main:\n%s", screen)
	}
}
