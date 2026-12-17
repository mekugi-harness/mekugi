package launch

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

type terminalStoryFrame struct {
	State string   `json:"state"`
	Draft string   `json:"draft"`
	Rows  []string `json:"rows"`
}

// The snapshot remains the regression assertion. This optional export supplies
// the same current renderer rows to the visual review catalog.
func writeTerminalStory(t *testing.T, snapshot, name string, columns int, frames []terminalStoryFrame) {
	t.Helper()
	dir := os.Getenv("MEKUGI_TERMINAL_STORY_DIR")
	if dir == "" {
		return
	}
	baseline, err := os.ReadFile(snapshot)
	if err != nil {
		t.Fatal(err)
	}
	story := struct {
		Snapshot     string               `json:"snapshot"`
		SnapshotHash string               `json:"snapshotHash"`
		Columns      int                  `json:"columns"`
		Frames       []terminalStoryFrame `json:"frames"`
	}{filepath.Base(snapshot), fmt.Sprintf("%x", sha256.Sum256(baseline)), columns, frames}
	data, err := json.MarshalIndent(story, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, name+".json"), append(data, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}
