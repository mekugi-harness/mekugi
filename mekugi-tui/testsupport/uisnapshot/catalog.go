package uisnapshot

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
)

type storyFrame struct {
	Source       string   `json:"source"`
	SnapshotHash string   `json:"snapshotHash"`
	Fixture      string   `json:"fixture"`
	Columns      int      `json:"columns"`
	Rows         []string `json:"rows"`
}

// Export only ordinary checked fixture paths from this checkout. The comparison
// still owns acceptance; the read-only gallery gets the actual asserted rows.
func recordStoryFrame(t testing.TB, dir, path string, rows []string, columns int) {
	t.Helper()
	root := os.Getenv("MEKUGI_TERMINAL_CATALOG_ROOT")
	if !filepath.IsAbs(root) || !filepath.IsAbs(dir) {
		t.Fatal("terminal catalog root and output must be absolute paths")
	}
	fullPath, err := filepath.Abs(path)
	if err != nil {
		t.Fatal(err)
	}
	relative, err := filepath.Rel(root, fullPath)
	if err != nil {
		t.Fatal(err)
	}
	source := filepath.ToSlash(relative)
	if !strings.HasPrefix(source, "mekugi-tui/") ||
		!strings.Contains(source, "/testdata/snapshots/") || filepath.Ext(source) != ".txt" {
		return
	}
	snapshot, err := os.ReadFile(fullPath)
	if err != nil {
		t.Fatal(err)
	}
	if columns == 0 {
		columns = 1
		for _, row := range rows {
			columns = max(columns, ansi.StringWidth(row))
		}
	}
	hash := sha256.Sum256(snapshot)
	story := storyFrame{
		Source: source, SnapshotHash: hex.EncodeToString(hash[:]),
		Fixture: t.Name(), Columns: columns, Rows: rows,
	}
	b, err := json.Marshal(story)
	if err != nil {
		t.Fatal(err)
	}
	key := sha256.Sum256(b)
	out, err := os.OpenFile(filepath.Join(dir, hex.EncodeToString(key[:])+".json"),
		os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if os.IsExist(err) {
		// Several lifecycle paths may assert the same observable frame.
		return
	}
	if err != nil {
		t.Fatal(err)
	}
	_, writeErr := out.Write(append(b, '\n'))
	closeErr := out.Close()
	if writeErr != nil {
		t.Fatal(writeErr)
	}
	if closeErr != nil {
		t.Fatal(closeErr)
	}
}
