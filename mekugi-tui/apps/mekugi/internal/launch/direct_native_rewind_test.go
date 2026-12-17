package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"slices"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
)

func taskRewindDialog(t *testing.T, unsafe bool, deletions ...string) (*nativeParitySnapshot, sessionapi.NativeEvent) {
	t.Helper()
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/revert/preview"] = func(jsontext.Value) any {
		if len(deletions) != 0 {
			return directRewindPreview{ChangeIDs: []string{"amber1"}, TaskFiles: &directRewindTasks{
				ChangeIDs: []string{"amber2"}, Delete: deletions, Restore: []string{"codex-example.json"},
			}}
		}
		if unsafe {
			return jsontext.Value(`{"changeIds":["amber1"],"taskReason":"Task file changed outside this thread: codex-example-2.json"}`)
		}
		return jsontext.Value(`{"changeIds":["amber1"],"taskFiles":{"changeIds":["amber2","amber3"],"delete":["codex-example-2.json"],"restore":["codex-example.json"]}}`)
	}
	f.server.mu.Unlock()
	f.send(sessionapi.NativeOperation{Command: new("/rewind")})
	menu := f.awaitMenu(sessionpresentation.MenuRewind).Frame.View.Menu
	f.send(sessionapi.NativeOperation{Menu: &sessionpresentation.MenuAction{
		Menu: menu.ID, Kind: sessionpresentation.MenuAccept, Choice: menu.Choices[0].Identity(),
	}})
	return f, f.awaitMenu(sessionpresentation.MenuRewindEdits)
}

func TestUISnapshotNativeTaskRewind(t *testing.T) {
	for _, tc := range []struct {
		name  string
		drift bool
	}{
		{"task-edits", false}, {"task-drift", true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f, event := taskRewindDialog(t, tc.drift)
			f.assert("rewind-"+tc.name, event, 74, 16)
		})
	}
}

func pagedTaskRewind(t *testing.T) (*nativeParitySnapshot, sessionapi.NativeEvent, []string) {
	t.Helper()
	deleted := []string{
		"codex-example-1.json", "codex-example-2.json", "codex-example-3.json",
		"codex-example-4.json", "codex-example-5.json", "codex-example-6.json",
	}
	f, event := taskRewindDialog(t, false, deleted...)
	return f, event, deleted
}

func TestUISnapshotNativeTaskRewindShort(t *testing.T) {
	f, event, _ := pagedTaskRewind(t)
	f.assert("rewind-task-short", event, 74, 12)
}

func TestNativeTaskRewindPages(t *testing.T) {
	f, event, deleted := pagedTaskRewind(t)
	render := func() string { return strings.Join(f.rows(event, 74, 12), "\n") }
	key := func(text string) {
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: text})
	}
	first := render()
	key("\x1b[B") // Keep workspace edits still deletes the listed files.
	key("\r")
	if len(f.client.calls) != 0 {
		t.Fatal("accepted before the last page was visible")
	}
	key("\x1b[6~")
	second := render()
	if !strings.Contains(second, "Restore codex-example.json") {
		t.Fatalf("missing last effect:\n%s", second)
	}
	for _, name := range deleted {
		if !strings.Contains(first+second, "Delete "+name) {
			t.Fatalf("missing deletion %s:\n%s\n%s", name, first, second)
		}
	}
	key("\x1b[5~")
	if back := render(); !strings.Contains(back, "Delete "+deleted[0]) {
		t.Fatalf("cannot return to first deletion:\n%s", back)
	}
	key("\x1b[6~")
	render()
	key("\r")
	if len(f.client.calls) != 1 || f.client.calls[0].operation.Menu == nil {
		t.Fatal("missing confirmation")
	}
	f.send(f.client.calls[0].operation)
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	requests := f.server.params["thread/revert"]
	var target directRewindTarget
	if len(requests) != 1 || json.Unmarshal(requests[0], &target) != nil || len(target.ExpectedChangeIDs) != 0 || target.ExpectedTaskFiles == nil || !slices.Equal(target.ExpectedTaskFiles.Delete, deleted) {
		t.Fatalf("wrong workspace choice or task consent: %s", requests)
	}
}

func TestNativeTaskRewindResizeAndCancel(t *testing.T) {
	f, event, deleted := pagedTaskRewind(t)
	key := func(text string) {
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: text})
	}
	f.rows(event, 74, 10)
	key("\x1b[6~")
	key("\x1b[6~") // Buffered keys cannot jump over a page.
	if page := strings.Join(f.rows(event, 74, 10), "\n"); !strings.Contains(page, "Delete "+deleted[3]) {
		t.Fatalf("skipped the middle page:\n%s", page)
	}
	if resized := strings.Join(f.rows(event, 74, 12), "\n"); !strings.Contains(resized, "Delete "+deleted[0]) {
		t.Fatalf("resize skipped unreviewed files:\n%s", resized)
	}
	key("\x1b[A") // Revert workspace edits
	f.rows(event, 74, 7)
	key("\r")
	key("\x1b")
	if len(f.client.calls) != 1 || f.client.calls[0].operation.Menu == nil || f.client.calls[0].operation.Menu.Kind != sessionpresentation.MenuDismiss {
		t.Fatal("an undersized review must allow cancel but not apply")
	}
}

func TestNativeTaskRewindChoices(t *testing.T) {
	for _, tc := range []struct {
		name   string
		choice int
		drift  bool
	}{
		{"cancel", 0, false}, {"keep", 1, false}, {"revert", 2, false}, {"leave", 1, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f, event := taskRewindDialog(t, tc.drift)
			menu := event.Frame.View.Menu
			f.send(sessionapi.NativeOperation{Menu: &sessionpresentation.MenuAction{
				Menu: menu.ID, Kind: sessionpresentation.MenuAccept, Choice: menu.Choices[tc.choice].Identity(),
			}})
			f.server.mu.Lock()
			defer f.server.mu.Unlock()
			requests := f.server.params["thread/revert"]
			if tc.name == "cancel" {
				if len(requests) != 0 {
					t.Fatalf("cancel sent %s", requests)
				}
				return
			}
			var target directRewindTarget
			if len(requests) != 1 || json.Unmarshal(requests[0], &target) != nil {
				t.Fatalf("unexpected rewind requests: %s", requests)
			}
			if target.LeaveTaskFilesAlone != tc.drift || (target.ExpectedTaskFiles == nil) != tc.drift {
				t.Fatalf("task consent: %s", requests[0])
			}
			if !tc.drift && (!slices.Equal(target.ExpectedTaskFiles.ChangeIDs, []string{"amber2", "amber3"}) || !slices.Equal(target.ExpectedTaskFiles.Delete, []string{"codex-example-2.json"})) {
				t.Fatalf("lost task preview: %s", requests[0])
			}
			if (len(target.ExpectedChangeIDs) > 0) != (tc.name == "revert") {
				t.Fatalf("workspace consent: %s", requests[0])
			}
		})
	}
}
