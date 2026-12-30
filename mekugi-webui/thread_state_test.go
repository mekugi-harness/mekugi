package webui

import (
	"bytes"
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func TestThreadStateAPI(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "thread-state.json")
	server := httptest.NewServer(NewHandler(Options{ThreadsFile: path}))
	t.Cleanup(server.Close)

	getStates := func() []ThreadState {
		t.Helper()
		resp, err := server.Client().Get(server.URL + "/api/threads/state")
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("GET status = %d", resp.StatusCode)
		}
		var payload threadStatesPayload
		if err := json.UnmarshalRead(resp.Body, &payload); err != nil {
			t.Fatal(err)
		}
		return payload.States
	}

	if got := getStates(); len(got) != 0 {
		t.Fatalf("initial states = %+v", got)
	}

	put := func(machineID, threadID string, state ThreadState) int {
		t.Helper()
		data, err := json.Marshal(state)
		if err != nil {
			t.Fatal(err)
		}
		req, err := http.NewRequestWithContext(t.Context(), http.MethodPut, server.URL+"/api/threads/state/"+machineID+"/"+threadID, bytes.NewReader(data))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		resp, err := server.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		return resp.StatusCode
	}

	if status := put("m1", "t1", ThreadState{MachineID: "m1", ThreadID: "t1", Pinned: true, ReadAt: 1000, StateKey: "idle"}); status != http.StatusOK {
		t.Fatalf("PUT status = %d", status)
	}
	if status := put("m1", "t2", ThreadState{MachineID: "m1", ThreadID: "t2", Unread: true}); status != http.StatusOK {
		t.Fatalf("PUT status = %d", status)
	}

	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if perm := info.Mode().Perm(); perm != 0o600 {
		t.Fatalf("file perm = %o, want 0600", perm)
	}

	states := getStates()
	if len(states) != 2 {
		t.Fatalf("states len = %d, want 2", len(states))
	}

	// Clearing all fields removes the persisted entry.
	if status := put("m1", "t2", ThreadState{MachineID: "m1", ThreadID: "t2"}); status != http.StatusOK {
		t.Fatalf("PUT empty status = %d", status)
	}
	if states = getStates(); len(states) != 1 || states[0].ThreadID != "t1" {
		t.Fatalf("after clear states = %+v", states)
	}

	// Reject mismatched IDs.
	if status := put("m1", "t1", ThreadState{MachineID: "other", ThreadID: "t1", Pinned: true}); status != http.StatusBadRequest {
		t.Fatalf("mismatch status = %d, want 400", status)
	}

	// DELETE removes the entry.
	req, err := http.NewRequestWithContext(t.Context(), http.MethodDelete, server.URL+"/api/threads/state/m1/t1", nil)
	if err != nil {
		t.Fatal(err)
	}
	resp, err := server.Client().Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusNoContent {
		t.Fatalf("DELETE status = %d, want 204", resp.StatusCode)
	}
	if states = getStates(); len(states) != 0 {
		t.Fatalf("after delete states = %+v", states)
	}
}

func TestThreadStatePreservesExistingDirectoryPermissions(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "existing")
	if err := os.Mkdir(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "thread-state.json")
	server := httptest.NewServer(NewHandler(Options{ThreadsFile: path}))
	t.Cleanup(server.Close)

	req, err := http.NewRequestWithContext(
		t.Context(),
		http.MethodPut,
		server.URL+"/api/threads/state/m1/t1",
		bytes.NewBufferString("{\"pinned\":true}"),
	)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := server.Client().Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("PUT status = %d", resp.StatusCode)
	}

	dirInfo, err := os.Stat(dir)
	if err != nil {
		t.Fatal(err)
	}
	if perm := dirInfo.Mode().Perm(); perm != 0o755 {
		t.Fatalf("existing dir perm = %o, want 0755", perm)
	}
	fileInfo, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if perm := fileInfo.Mode().Perm(); perm != 0o600 {
		t.Fatalf("file perm = %o, want 0600", perm)
	}
}

func TestThreadStatePartialPatchPreservesUnmentionedFields(t *testing.T) {
	path := filepath.Join(t.TempDir(), "thread-state.json")
	server := httptest.NewServer(NewHandler(Options{ThreadsFile: path}))
	t.Cleanup(server.Close)

	putRaw := func(body string) ThreadState {
		t.Helper()
		req, err := http.NewRequestWithContext(
			t.Context(),
			http.MethodPut,
			server.URL+"/api/threads/state/m1/t1",
			bytes.NewBufferString(body),
		)
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		resp, err := server.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("PUT status = %d", resp.StatusCode)
		}
		var got ThreadState
		if err := json.UnmarshalRead(resp.Body, &got); err != nil {
			t.Fatal(err)
		}
		return got
	}

	got := putRaw(`{"alias":"Branch title"}`)
	if got.Alias != "Branch title" {
		t.Fatalf("alias not saved: %+v", got)
	}
	got = putRaw("{\"pinned\":true}")
	if !got.Pinned || got.Alias != "Branch title" {
		t.Fatalf("expected pinned=true, got %+v", got)
	}
	got = putRaw("{\"readAt\":2000,\"stateKey\":\"idle\",\"unread\":false}")
	if !got.Pinned || got.ReadAt != 2000 || got.StateKey != "idle" || got.Unread {
		t.Fatalf("read patch erased pinned or failed merge: %+v", got)
	}
	got = putRaw(`{"expectedReadAt":0,"unread":true,"firstUnread":{"itemId":"stale"}}`)
	if got.Unread || got.FirstUnread != (UnreadPosition{}) || !got.Pinned || got.ReadAt != 2000 {
		t.Fatalf("late background notification replaced a read: %+v", got)
	}
	got = putRaw(`{"readAt":1000,"stateKey":"running","unread":false}`)
	if got.StateKey != "idle" || got.ReadAt != 2000 {
		t.Fatalf("stale read replaced a newer acknowledgement: %+v", got)
	}
	got = putRaw(`{"expectedReadAt":2000,"unread":true,"firstUnread":{"turnId":"t","itemId":"first"}}`)
	if !got.Unread || !got.Pinned {
		t.Fatalf("new activity ignored: %+v", got)
	}
	got = putRaw(`{"expectedReadAt":2000,"unread":true,"firstUnread":{"itemId":"later"}}`)
	if got.FirstUnread != (UnreadPosition{TurnID: "t", ItemID: "first"}) {
		t.Fatalf("second notification moved the first unread message: %+v", got)
	}
	got = putRaw("{\"pinned\":false}")
	if got.Pinned || got.ReadAt != 2000 || got.StateKey != "idle" {
		t.Fatalf("unpin patch erased readAt/stateKey: %+v", got)
	}
	got = putRaw("{\"archived\":true,\"unpinned\":true}")
	if !got.Archived || !got.Unpinned || got.ReadAt != 2000 {
		t.Fatalf("archived/unpinned patch failed: %+v", got)
	}
	got = putRaw("{\"archived\":false,\"unpinned\":false}")
	if got.Archived || got.Unpinned || got.ReadAt != 2000 {
		t.Fatalf("clearing archived/unpinned failed: %+v", got)
	}
	got = putRaw(`{"readAt":3000,"unread":false}`)
	if got.Unread || got.FirstUnread != (UnreadPosition{}) {
		t.Fatalf("acknowledged message retained: %+v", got)
	}
}

func TestThreadStateStoreSkipsNoopWritesAndDetectsExternalChanges(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "thread-state.json")
	store := newThreadStateStore(path)

	if _, err := store.patch("m1", "t1", threadStatePatch{Pinned: new(true)}); err != nil {
		t.Fatal(err)
	}
	info1, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}

	// Repeating an identical patch must not rewrite the file on disk.
	if _, err := store.patch("m1", "t1", threadStatePatch{Pinned: new(true)}); err != nil {
		t.Fatal(err)
	}
	info2, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if !os.SameFile(info1, info2) {
		t.Fatal("no-op patch rewrote thread-state file")
	}

	// External modification must invalidate the in-memory cache.
	external := []byte("{\"states\":[{\"machineId\":\"m1\",\"threadId\":\"t2\",\"pinned\":true}]}\n")
	if err := os.WriteFile(path, external, 0o600); err != nil {
		t.Fatal(err)
	}
	states, err := store.list()
	if err != nil {
		t.Fatal(err)
	}
	if len(states) != 1 || states[0].ThreadID != "t2" {
		t.Fatalf("after external write states = %+v, want [t2]", states)
	}
}
