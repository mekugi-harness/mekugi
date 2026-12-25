package launch

import (
	"fmt"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func groupedReadFrame(t *testing.T, width int) (*nativeParitySnapshot, sessionapi.NativeEvent, []string) {
	t.Helper()
	f := newNativeParitySnapshot(t)
	for i, name := range []string{"rules.md", "tasks.md", "implementation.md"} {
		f.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn","item":{"type":"commandExecution","id":"%[1]s","command":"cat %[1]s","status":"completed","exitCode":0,"aggregatedOutput":"%[2]s"}}`, name, strings.Repeat(name+"\\n", i+2)))
	}
	ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 3 })
	rows := f.rows(ev, width, 18)
	return f, ev, rows
}

func pointRead(t *testing.T, f *nativeParitySnapshot, rows []string, name, button string) {
	t.Helper()
	for y, row := range rows {
		line := ansi.Strip(row)
		if before, _, ok := strings.Cut(line, name); ok {
			f.client.dispatch(terminalsession.Input{Kind: terminalsession.MouseInput, Text: fmt.Sprintf("\x1b[<%s;%d;%dM", button, ansi.StringWidth(before)+1, y+1)})
			if button == "0" {
				f.client.dispatch(terminalsession.Input{Kind: terminalsession.MouseInput, Text: fmt.Sprintf("\x1b[<0;%d;%dm", ansi.StringWidth(before)+1, y+1)})
			}
			return
		}
	}
	t.Fatalf("missing %q in %s", name, ansi.Strip(strings.Join(rows, "\n")))
}

func TestUISnapshotNativeGroupedRead(t *testing.T) {
	f, ev, rows := groupedReadFrame(t, 52)
	pointRead(t, f, rows, "rules.md", "35")
	rows = f.rows(ev, 52, 18)
	for i, row := range rows {
		if strings.Contains(ansi.Strip(row), "rules.md") {
			uisnapshot.AssertTerminal(t, "testdata/snapshots/native-grouped-read.txt", rows[i:i+4], 52)
			return
		}
	}
	t.Fatal("missing read")
}

func TestNativeGroupedReadPointer(t *testing.T) {
	for _, width := range []int{120, 52} {
		t.Run(fmt.Sprint(width), func(t *testing.T) {
			f, ev, rows := groupedReadFrame(t, width)
			names := []string{"rules.md", "tasks.md", "implementation.md"}
			if strings.Count(ansi.Strip(strings.Join(rows, "\n")), "Read") != 1 {
				t.Fatal("expected one Read heading")
			}
			for i, name := range names {
				row := 0
				if width == 52 {
					row = i
				}
				if !strings.Contains(ansi.Strip(rows[row]), name) {
					t.Fatalf("missing %s on row %d", name, row)
				}
				pointRead(t, f, rows, name, "35")
				rows = f.rows(ev, width, 18)
				screen := strings.Join(rows, "\n")
				if strings.Count(screen, "\x1b[4m") != 1 || !strings.Contains(screen, "\x1b[4m"+[]string{"(2 lines)", "(3 lines)", "(4 lines)"}[i]) {
					t.Fatalf("hover %s: %q", name, rows[:3])
				}
			}
			pointRead(t, f, rows, "Read", "35")
			rows = f.rows(ev, width, 18)
			if strings.Contains(strings.Join(rows, "\n"), "\x1b[4m") {
				t.Fatal("heading highlighted a target")
			}
			for i, name := range names {
				pointRead(t, f, rows, name, "0")
				var request *sessionapi.NativeDetailRequest
				for _, call := range f.client.calls {
					if call.operation.Details != nil {
						request = call.operation.Details
					}
				}
				f.client.calls = nil
				if request == nil {
					t.Fatalf("no request for %s", name)
				}
				f.send(sessionapi.NativeOperation{Details: request})
				details := f.await(func(ev sessionapi.NativeEvent) bool {
					return ev.Frame.Details != nil && ev.Frame.Details.Output != nil &&
						len(ev.Frame.Details.View.Pages) == len(names) &&
						ev.Frame.Details.Selected == ev.Frame.Details.View.Pages[i].ID &&
						ev.Frame.Details.Output.Page == ev.Frame.Details.View.Pages[i].ID
				}).Frame.Details
				if len(details.View.Pages) != 3 || details.Selected != details.View.Pages[i].ID {
					t.Fatalf("wrong Details tab for %s: %s", name, details.Selected)
				}
				if got := details.Output.View.Lines; len(got) != i+2 || got[0] != name {
					t.Fatalf("%s selected %q from %+v", name, got, request)
				}
				t.Logf("%s opened %s (%d lines)", name, details.Selected, len(details.Output.View.Lines))
			}
		})
	}
}
