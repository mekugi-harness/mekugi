package webui

import (
	json "encoding/json/v2"
	"errors"
	"io"
	"net/http"
	"slices"
	"strings"
)

// UnreadPosition identifies the first background message, or the last
// acknowledged update when a detached native receipt repeats an old turn.
type UnreadPosition struct {
	TurnID string `json:"turnId,omitempty"`
	ItemID string `json:"itemId,omitempty"`
	After  int64  `json:"after,omitzero"`
}

// ThreadState describes server-side web UI state for a thread on a machine.
type ThreadState struct {
	MachineID     string         `json:"machineId"`
	ThreadID      string         `json:"threadId"`
	Pinned        bool           `json:"pinned,omitempty"`
	Unpinned      bool           `json:"unpinned,omitempty"`
	Alias         string         `json:"alias,omitempty"`
	Archived      bool           `json:"archived,omitempty"`
	ReadUpdatedAt *int64         `json:"readUpdatedAt,omitempty"`
	ReadAt        int64          `json:"readAt,omitempty"`
	StateKey      string         `json:"stateKey,omitempty"`
	FirstUnread   UnreadPosition `json:"firstUnread,omitzero"`
	Unread        bool           `json:"unread,omitempty"`
}

func (s ThreadState) isEmpty() bool {
	return !s.Pinned && !s.Unpinned && !s.Archived && s.Alias == "" && s.ReadAt == 0 && s.StateKey == "" && !s.Unread
}

func equalInt64Ptr(a, b *int64) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
}

func equalThreadState(a, b ThreadState) bool {
	return a.MachineID == b.MachineID &&
		a.ThreadID == b.ThreadID &&
		a.Pinned == b.Pinned &&
		a.Unpinned == b.Unpinned &&
		a.Alias == b.Alias &&
		a.Archived == b.Archived &&
		a.ReadAt == b.ReadAt &&
		a.StateKey == b.StateKey &&
		a.FirstUnread == b.FirstUnread &&
		a.Unread == b.Unread &&
		equalInt64Ptr(a.ReadUpdatedAt, b.ReadUpdatedAt)
}

type threadStatePatch struct {
	MachineID      string         `json:"machineId,omitempty"`
	ThreadID       string         `json:"threadId,omitempty"`
	ReadUpdatedAt  *int64         `json:"readUpdatedAt,omitempty"`
	ExpectedReadAt *int64         `json:"expectedReadAt,omitempty"`
	Pinned         *bool          `json:"pinned,omitempty"`
	Unpinned       *bool          `json:"unpinned,omitempty"`
	Alias          *string        `json:"alias,omitempty"`
	Archived       *bool          `json:"archived,omitempty"`
	ReadAt         *int64         `json:"readAt,omitempty"`
	StateKey       *string        `json:"stateKey,omitempty"`
	FirstUnread    UnreadPosition `json:"firstUnread,omitzero"`
	Unread         *bool          `json:"unread,omitempty"`
}

type threadStatesPayload struct {
	States []ThreadState `json:"states"`
}

type threadStateStore struct {
	store *collectionStore[ThreadState]
}

func newThreadStateStore(path string) *threadStateStore {
	return &threadStateStore{
		store: newCollectionStore(
			path,
			".thread-state-*.tmp",
			false,
			func(data []byte) ([]ThreadState, error) {
				var payload threadStatesPayload
				if err := json.Unmarshal(data, &payload); err != nil {
					return nil, err
				}
				return payload.States, nil
			},
			func(items []ThreadState) ([]byte, error) {
				return json.Marshal(threadStatesPayload{States: items})
			},
		),
	}
}

func (s *threadStateStore) list() ([]ThreadState, error) {
	return s.store.list()
}

func (s *threadStateStore) patch(machineID, threadID string, patch threadStatePatch) (ThreadState, error) {
	var merged ThreadState
	err := s.store.update(func(current []ThreadState) ([]ThreadState, bool) {
		index := slices.IndexFunc(current, func(item ThreadState) bool {
			return item.MachineID == machineID && item.ThreadID == threadID
		})
		if index >= 0 {
			merged = current[index]
		} else {
			merged = ThreadState{MachineID: machineID, ThreadID: threadID}
		}
		if patch.Pinned != nil {
			merged.Pinned = *patch.Pinned
		}
		if patch.Unpinned != nil {
			merged.Unpinned = *patch.Unpinned
		}
		if patch.Alias != nil {
			merged.Alias = strings.TrimSpace(*patch.Alias)
		}
		if patch.Archived != nil {
			merged.Archived = *patch.Archived
		}
		// A background tab can report the same event after another tab has
		// acknowledged it. Merge pins independently of the read cursor.
		if patch.ExpectedReadAt != nil && *patch.ExpectedReadAt != merged.ReadAt ||
			patch.ReadAt != nil && *patch.ReadAt < merged.ReadAt {
			patch.ReadAt, patch.StateKey, patch.Unread = nil, nil, nil
		}
		if patch.ReadAt != nil {
			merged.ReadAt = *patch.ReadAt
			merged.ReadUpdatedAt = patch.ReadUpdatedAt
		}
		if patch.StateKey != nil {
			merged.StateKey = strings.TrimSpace(*patch.StateKey)
		}
		if patch.Unread != nil {
			if !*patch.Unread {
				merged.FirstUnread = UnreadPosition{}
			} else if !merged.Unread || patch.ReadAt != nil {
				// A second tab reporting a later message must not move the anchor.
				merged.FirstUnread = patch.FirstUnread
			}
			merged.Unread = *patch.Unread
		}
		if merged.isEmpty() {
			if index >= 0 {
				return slices.Delete(current, index, index+1), true
			}
			return current, false
		}
		if index >= 0 {
			if equalThreadState(current[index], merged) {
				return current, false
			}
			current[index] = merged
			return current, true
		}
		return append(current, merged), true
	})
	if err != nil {
		return ThreadState{}, err
	}
	return merged, nil
}

func (s *threadStateStore) delete(machineID, threadID string) error {
	return s.store.update(func(current []ThreadState) ([]ThreadState, bool) {
		before := len(current)
		next := slices.DeleteFunc(current, func(item ThreadState) bool {
			return item.MachineID == machineID && item.ThreadID == threadID
		})
		return next, len(next) != before
	})
}

func validThreadID(id string) bool {
	return validResourceID(id, 256)
}

func validateThreadStatePatch(machineID, threadID string, raw threadStatePatch) error {
	if raw.MachineID != "" && raw.MachineID != machineID {
		return errors.New("machine id does not match path")
	}
	if raw.ThreadID != "" && raw.ThreadID != threadID {
		return errors.New("thread id does not match path")
	}
	if raw.ReadUpdatedAt != nil && (*raw.ReadUpdatedAt < 0 || raw.ReadAt == nil) {
		return errors.New("readUpdatedAt requires readAt and a non-negative value")
	}
	if raw.ReadAt != nil && *raw.ReadAt < 0 {
		return errors.New("readAt must be non-negative")
	}
	return nil
}

func (h assetHandler) serveThreadStates(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	store := h.threads
	if store == nil {
		store = newThreadStateStore("")
	}
	if r.URL.Path == "/api/threads/state" {
		if r.Method != http.MethodGet {
			w.Header().Set("Allow", "GET")
			http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
			return
		}
		states, err := store.list()
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Thread state could not be read from the server."})
			return
		}
		writeJSON(w, http.StatusOK, threadStatesPayload{States: states})
		return
	}
	rest := strings.TrimPrefix(r.URL.Path, "/api/threads/state/")
	parts := strings.Split(rest, "/")
	if len(parts) != 2 || !validMachineID(parts[0]) || !validThreadID(parts[1]) {
		http.Error(w, "Invalid thread state path", http.StatusBadRequest)
		return
	}
	machineID, threadID := parts[0], parts[1]
	switch r.Method {
	case http.MethodPut:
		body := http.MaxBytesReader(w, r.Body, 16<<10)
		data, err := io.ReadAll(body)
		if err != nil {
			http.Error(w, "Invalid request body", http.StatusBadRequest)
			return
		}
		var raw threadStatePatch
		if err := json.Unmarshal(data, &raw); err != nil {
			http.Error(w, "Invalid JSON payload", http.StatusBadRequest)
			return
		}
		if err := validateThreadStatePatch(machineID, threadID, raw); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		saved, err := store.patch(machineID, threadID, raw)
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Thread state could not be saved on the server."})
			return
		}
		writeJSON(w, http.StatusOK, saved)
	case http.MethodDelete:
		if err := store.delete(machineID, threadID); err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Thread state could not be saved on the server."})
			return
		}
		w.WriteHeader(http.StatusNoContent)
	default:
		w.Header().Set("Allow", "PUT, DELETE")
		http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
	}
}
