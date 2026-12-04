package launch

import (
	"encoding/json/jsontext"
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestNativeFileChangeApprovalPickerResponse(t *testing.T) {
	for _, tc := range []struct {
		name, fields, key, decision string
		choices                     int
	}{
		{"allow once", `,"reason":"Recursively remove the tree?"`, "1", "accept", 2},
		{"deny", `,"reason":"Recursively remove the tree?"`, "2", "decline", 2},
		{"empty reason", `,"reason":""`, "2", "decline", 2},
		{"grant root", `,"grantRoot":"/outside"`, "2", "decline", 2},
		{"no reason or root", `,"reason":null,"grantRoot":null`, "2", "acceptForSession", 3},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			f.server.send(t, map[string]any{
				"jsonrpc": "2.0", "id": 108, "method": "item/fileChange/requestApproval",
				"params": jsontext.Value(`{"threadId":"thr-main","turnId":"turn-1","itemId":"fs-1"` + tc.fields + `}`),
			})
			ev := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Approvals) == 1 })
			if got := len(ev.Frame.Approvals[0].Choices); got != tc.choices {
				t.Fatalf("file-change picker has %d choices, want %d", got, tc.choices)
			}
			f.rows(ev, 74, 24)
			for _, key := range []string{tc.key, "\r"} {
				f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key})
				f.client.refresh(time.Now())
			}
			i := slices.IndexFunc(f.client.calls, func(call *nativeClientCall) bool { return call.operation.Approval != nil })
			if i < 0 {
				t.Fatal("picker did not submit the approval decision")
			}
			f.send(f.client.calls[i].operation)
			// A subsequent RPC round trip ensures the peer has read the response.
			if err := f.conn.wire.Call(f.ctx, "thread/list", map[string]any{}, nil); err != nil {
				t.Fatal(err)
			}
			f.server.mu.Lock()
			got := string(f.server.responses["108"])
			f.server.mu.Unlock()
			if want := `{"decision":"` + tc.decision + `"}`; got != want {
				t.Fatalf("native response = %s, want %s", got, want)
			}
		})
	}
}

func TestUISnapshotNativeActivityApproval(t *testing.T) {
	f := newNativeParitySnapshot(t)
	item := func(method, payload string) {
		f.notify(method, `{"threadId":"thr-main","turnId":"turn-1","item":`+payload+`}`)
	}
	request := func(requestID int, method, itemID string) {
		f.server.send(t, map[string]any{
			"jsonrpc": "2.0", "id": requestID, "method": method,
			"params": map[string]any{
				"threadId": "thr-main", "turnId": "turn-1", "itemId": itemID,
			},
		})
	}
	open := func(seq uint64) {
		f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{
			Kind: sessionapi.NativeEntryDetails, Source: seq,
		}})
	}
	snapshot := func(suffix, label string, ev sessionapi.NativeEvent) {
		t.Helper()
		const width = 94
		rows := append(f.rows(ev, width, 20), "plain after activity")
		screen := ansi.Strip(strings.Join(rows, "\n"))
		if !strings.Contains(screen, label) {
			t.Fatalf("rendered activity missing %q:\n%s", label, screen)
		}
		t.Logf("Rendered %s:\n%s", suffix, screen)
		uisnapshot.AssertTerminal(t, "testdata/snapshots/native-activity-approval-"+suffix+".txt", rows, width)
	}
	has := func(ev sessionapi.NativeEvent, label string) bool {
		if ev.Frame.Main == nil {
			return false
		}
		for _, entry := range ev.Frame.Main.Entries {
			for _, value := range entry.Values {
				if value.Approval == label {
					return true
				}
			}
		}
		return false
	}
	for _, tc := range []struct {
		id, kind, command, decision, label, status string
		choice                                     int
	}{
		{"inspect", "commandExecution", "pwd", "approved", "Approved", "completed", 0},
		{"cleanup", "commandExecution", "false", "denied", "Denied", "declined", 2},
		{"patch", "fileChange", "", "approvedForSession", "Approved for this session", "completed", 1},
	} {
		itemJSON := func(status string) string {
			if tc.kind == "fileChange" {
				return fmt.Sprintf(`{"type":"fileChange","id":%q,"status":%q,"changes":[{"path":"notes.txt","kind":{"type":"add"},"diff":"hello\n"}]}`,
					tc.id, status)
			}
			return fmt.Sprintf(`{"type":"commandExecution","id":%q,"command":%q,"cwd":"/tmp/ws","status":%q,"commandActions":[]}`,
				tc.id, tc.command, status)
		}
		f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-1","status":"inProgress"}}`)
		item("item/started", itemJSON("inProgress"))
		request(149, "item/"+tc.kind+"/requestApproval", tc.id)
		pending := f.await(func(ev sessionapi.NativeEvent) bool {
			return len(ev.Frame.Approvals) == 1 && has(ev, "Pending Approval")
		})
		if tc.id == "inspect" {
			snapshot("pending", "Pending Approval", pending)
		}
		seq := pending.Frame.Main.Entries[len(pending.Frame.Main.Entries)-1].Seq
		open(seq)
		pendingDetails := f.await(func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Details != nil && slices.ContainsFunc(ev.Frame.Details.View.Pages,
				func(page sessionpresentation.DetailItem) bool { return page.Approval == "Pending Approval" })
		})
		if tc.id == "inspect" {
			f.client.prompts.approvals.Hide()
			snapshot("pending-details", "Approval: Pending Approval", pendingDetails)
		}
		f.send(sessionapi.NativeOperation{Approval: &sessionpresentation.ApprovalIntent{Request: "149", Choice: tc.choice}})
		f.notify("item/approval/updated", fmt.Sprintf(`{"threadId":"thr-main","turnId":"turn-1","itemId":%q,"approval":%q}`, tc.id, tc.decision))
		item("item/completed", itemJSON(tc.status))
		settled := f.await(func(ev sessionapi.NativeEvent) bool {
			if ev.Frame.Details == nil || !has(ev, tc.label) || len(ev.Frame.Approvals) != 0 {
				return false
			}
			return slices.ContainsFunc(ev.Frame.Details.View.Pages, func(page sessionpresentation.DetailItem) bool {
				return page.Approval == tc.label
			}) && slices.ContainsFunc(ev.Frame.Main.Entries, func(entry activity.Entry) bool {
				return entry.Seq == seq && entry.ItemComplete
			})
		})
		snapshot(tc.decision, tc.label, settled)
		closeID := settled.Frame.Details.View.ID
		f.send(sessionapi.NativeOperation{CloseDetails: &closeID})
	}
}

func TestDirectNativeReopenedActivityApproval(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws","turns":[{"id":"previous","status":"completed","items":[
			{"type":"commandExecution","id":"settled","command":"pwd","status":"completed","approval":"approvedForSession"},
			{"type":"commandExecution","id":"automatic","command":"echo automatic","status":"completed"}
		]}]}}`)
	}
	f.server.mu.Unlock()
	f.conn.reloadThreadTranscript(f.ctx, "thr-main")
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2
	})
	got := []string{ev.Frame.Main.Entries[0].Values[0].Approval, ev.Frame.Main.Entries[1].Values[0].Approval}
	if want := []string{"Approved for this session", ""}; !slices.Equal(got, want) {
		t.Fatalf("reopened approval labels: got %q, want %q", got, want)
	}
}
