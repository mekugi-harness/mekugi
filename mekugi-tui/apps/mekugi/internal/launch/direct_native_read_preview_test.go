package launch

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotNativeReadEventContents(t *testing.T) {
	f := newNativeParitySnapshot(t)
	ws := t.TempDir()
	first, second := filepath.Join(ws, "first.ts"), filepath.Join(ws, "second.ts")
	write := func(path, text string) {
		t.Helper()
		if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	write(first, "const first = 1;\n")
	write(second, "const beforeRead = 0;\n")
	f.notify("item/completed", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn","item":{
		"type":"commandExecution","id":"code-mode-read:g1:82","command":"fs.readFile first.ts second.ts",
		"cwd":%[1]q,"status":"completed","exitCode":0,"display":{
			"script":"fs.readFile first.ts second.ts","segments":[],"stepKinds":["read"],
			"stepDetails":[{"type":"reads","targets":[{"path":"first.ts","ranges":[]},{"path":"second.ts","ranges":[]}]}],
			"effectiveCwd":%[1]q
		}
	}}`, ws))
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	if err := os.Remove(first); err != nil {
		t.Fatal(err)
	}
	write(second, "const current = 2;\nexport { current };\n")

	const width, height = 90, 21
	rows := f.rows(ev, width, height)
	pointRead(t, f, rows, "second.ts", "0")
	sendQueued := func(match func(sessionapi.NativeOperation) bool) sessionapi.NativeOperation {
		t.Helper()
		for _, call := range f.client.calls {
			op := call.operation
			if match(op) {
				f.client.calls = nil
				f.send(op)
				if call.after != nil {
					call.after(nil)
				}
				return op
			}
		}
		t.Fatal("terminal did not request the selected content")
		return sessionapi.NativeOperation{}
	}
	sendQueued(func(op sessionapi.NativeOperation) bool { return op.Details != nil })
	opened := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Details != nil })
	rows = f.rows(opened, width, height)
	if screen := ansi.Strip(strings.Join(rows, "\n")); !strings.Contains(screen, "Loading current file") || strings.Contains(screen, "No output") {
		t.Fatalf("pending file preview did not render correctly:\n%s", screen)
	}
	hydrate := func() sessionapi.NativeEvent {
		t.Helper()
		f.client.hydrateDetails()
		op := sendQueued(func(op sessionapi.NativeOperation) bool { return op.DetailOutput != nil })
		return f.await(func(ev sessionapi.NativeEvent) bool {
			d := ev.Frame.Details
			return d != nil && d.Output != nil && d.Output.DetailOutputRequest == *op.DetailOutput
		})
	}
	loaded := hydrate()
	rows = f.rows(loaded, width, height)
	screen := ansi.Strip(strings.Join(rows, "\n"))
	if !strings.Contains(screen, "const current = 2;") || !strings.Contains(screen, "export { current };") ||
		strings.Contains(screen, "beforeRead") || strings.Contains(screen, "No output") || strings.Contains(screen, "f open") {
		t.Fatalf("clicked read should display current content without another action:\n%s", screen)
	}
	for i, row := range rows {
		if strings.Contains(ansi.Strip(row), "Current file contents") {
			uisnapshot.AssertTerminal(t, "testdata/snapshots/native-read-event-contents.txt", rows[i-1:i+6], width)
			break
		}
		if i == len(rows)-1 {
			t.Fatal("missing current-file label")
		}
	}

	// The other file is reachable without leaving the event. A file removed
	// since the read must not fall through to the other file's contents.
	f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b[Z"})
	missing := hydrate()
	screen = ansi.Strip(strings.Join(f.rows(missing, width, height), "\n"))
	if !strings.Contains(screen, "Current file unavailable") || strings.Contains(screen, "const current = 2;") {
		t.Fatalf("deleted sibling did not get a clear, isolated preview error:\n%s", screen)
	}
}
