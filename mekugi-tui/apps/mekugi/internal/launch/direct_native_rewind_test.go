package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"slices"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
)

func taskRewindDialog(t *testing.T, unsafe bool) (*nativeParitySnapshot, sessionapi.NativeEvent) {
	t.Helper()
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/revert/preview"] = func(jsontext.Value) any {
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
