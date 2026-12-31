package terminalview

import (
	"io"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

func TestGeneratedFilesSortLastAndCollapseByDefault(t *testing.T) {
	t.Parallel()

	genChunk := presentation.Chunk{
		Key:          "c1:/repo/schema/out.json",
		Workspace:    "/repo",
		CaptureOrder: 1,
		Generated:    true,
		Deferred:     true,
		Catalog:      presentation.CatalogState{Before: "a", After: "b"},
		Review: diffmodel.ReviewFile{
			BeforePath: "/repo/schema/out.json",
			AfterPath:  "/repo/schema/out.json",
			Diff:       "@@ -1 +1 @@\n-old\n+new\n",
		},
		Origin: presentation.Origin{Change: "c1", Caller: "/root", Source: "fs"},
	}
	normalChunk := presentation.Chunk{
		Key:          "c2:/repo/src/main.go",
		Workspace:    "/repo",
		CaptureOrder: 2,
		Deferred:     true,
		Catalog:      presentation.CatalogState{Before: "c", After: "d"},
		Review: diffmodel.ReviewFile{
			BeforePath: "/repo/src/main.go",
			AfterPath:  "/repo/src/main.go",
			Diff:       "@@ -1 +1 @@\n-a\n+b\n",
		},
		Origin: presentation.Origin{Change: "c2", Caller: "/root", Source: "fs"},
	}

	files := presentation.GroupCaptures([]presentation.Chunk{genChunk, normalChunk})
	pane := NewPane("/repo", diffrender.DarkTheme)
	pane.Update(presentation.Publication{Files: files}, "")

	// View sorts non-generated files before generated files.
	if got := pane.view.Files; len(got) != 2 || got[0].Path != "/repo/src/main.go" || got[1].Path != "/repo/schema/out.json" {
		t.Fatalf("unexpected file order: %+v", got)
	}

	// Both Tree and Flat navigator place generated files and generated-only folders last.
	pane.navigation.Rebuild(pane.files, "/repo")
	if len(pane.navigation.Matches) != 2 || pane.files[pane.navigation.Matches[0]].Generated || !pane.files[pane.navigation.Matches[1]].Generated {
		t.Fatalf("expected non-generated before generated in tree matches, got %+v", pane.navigation.Matches)
	}
	lastEntry := pane.navigation.Entries[len(pane.navigation.Entries)-1]
	if lastEntry.File < 0 || !pane.files[lastEntry.File].Generated {
		t.Fatalf("expected generated file at bottom of tree, got %+v", pane.navigation.Entries)
	}

	// Paint viewport at a height tall enough for both files: generated file starts collapsed.
	if err := pane.Paint(t.Context(), io.Discard, 100, 20); err != nil {
		t.Fatalf("paint failed: %v", err)
	}
	plain := ansi.Strip(strings.Join(pane.lines, "\n"))
	if !strings.Contains(plain, "schema/out.json") || !strings.Contains(plain, "generated") {
		t.Fatalf("expected generated badge in rendered diff, got:\n%s", plain)
	}
	if !strings.Contains(plain, "Enter") {
		t.Fatalf("expected Enter expand hint in collapsed diff, got:\n%s", plain)
	}
	if strings.Contains(plain, "-old") || strings.Contains(plain, "+new") {
		t.Fatalf("expected generated patch body to stay hidden while collapsed, got:\n%s", plain)
	}

	// PatchDemand asks for normal file first; once normal is loaded, it skips the collapsed generated file.
	req := pane.PatchDemand("t1")
	if req == nil || req.Key != pane.files[0].Key() {
		t.Fatalf("expected PatchDemand for normal file, got %+v", req)
	}
	pane.loaded = map[string]presentation.File{pane.files[0].Key(): pane.files[0]}
	if req := pane.PatchDemand("t1"); req != nil && !req.CountsOnly {
		t.Fatalf("expected no patch-body demand for collapsed generated file, got %+v", req)
	}

	// Stepping to the generated file and pressing Enter expands it and allows PatchDemand.
	pane.stepFile(1)
	if !pane.isCollapsed(pane.files[1]) {
		t.Fatalf("expected generated file to remain collapsed before Enter")
	}
	pane.Key("\r")
	if pane.isCollapsed(pane.files[1]) {
		t.Fatalf("expected Enter in diff pane to expand generated file")
	}
	if err := pane.Paint(t.Context(), io.Discard, 100, 20); err != nil {
		t.Fatalf("paint after expand failed: %v", err)
	}
	req = pane.PatchDemand("t1")
	if req == nil || req.CountsOnly || req.Key != pane.files[1].Key() {
		t.Fatalf("expected patch-body demand after expanding generated file, got %+v", req)
	}

	// Pressing Enter again collapses it.
	pane.Key("\r")
	if !pane.isCollapsed(pane.files[1]) {
		t.Fatalf("expected second Enter to re-collapse generated file")
	}
}
