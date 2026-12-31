package terminalview

import (
	"errors"
	"fmt"
	"io"
	"slices"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestCatalogViewportKeepsLargeWorkspaceBrowsable(t *testing.T) {
	const ws = "/repo"
	chunks := make([]presentation.Chunk, 0, 13015)
	for i := range 13015 {
		path := fmt.Sprintf("%s/node_modules/pkg/%05d.js", ws, i)
		if i == 13014 {
			path = ws + "/source.go"
		}
		chunk := liveDiffHighlightChunk("amber1:"+path, path, "")
		chunk.Review.Diff = ""
		chunk.Catalog = presentation.CatalogState{Before: "old", After: "new"}
		chunk.Deferred = true
		chunk.Origin = presentation.Origin{Change: "amber1", Caller: "/root"}
		chunks = append(chunks, chunk)
	}
	p := NewPane(ws, diffrender.DarkTheme)
	p.PublishReview(presentation.ReviewView{Workspace: ws, Revision: 1, Publication: presentation.Publication{}.With(presentation.GroupCaptures(chunks))})
	if !p.SelectFile(ws + "/source.go") {
		t.Fatal("source missing in workspace navigator")
	}
	paint := func() {
		t.Helper()
		if err := p.Paint(t.Context(), io.Discard, 120, 20); err != nil {
			t.Fatal(err)
		}
	}
	paint()
	want := chunks[len(chunks)-1]
	req := p.PatchDemand("thread")
	if req == nil || req.Key != want.Key || len(p.lines) > 100 {
		t.Fatalf("demand %+v, laid out %d rows for 20-row viewport", req, len(p.lines))
	}
	want.Review = uisnapshot.RenderReviewFile(want.Review.BeforePath, want.Review.AfterPath, "before\n", "after\n")
	want.Deferred = false
	p.ApplyPatch(*req, presentation.FilePatch{Captures: []presentation.Chunk{want}}, nil)
	paint()
	if !strings.Contains(ansi.Strip(strings.Join(p.lines, "\n")), "after") {
		t.Fatal("selected source not rendered")
	}
	p.SelectFile(chunks[0].Review.AfterPath)
	paint()
	req = p.PatchDemand("thread")
	if req == nil || req.Key != chunks[0].Key {
		t.Fatalf("wrong demand %+v", req)
	}
	p.ApplyPatch(*req, presentation.FilePatch{}, errors.New("patch exceeds the terminal renderer's source limit"))
	paint()
	if !strings.Contains(ansi.Strip(strings.Join(p.lines, "\n")), "patch exceeds the terminal renderer's source limit") {
		t.Fatal("missing per-file failure")
	}
	p.Key("n")
	paint()
	if next := p.PatchDemand("thread"); next == nil || next.Key == req.Key {
		t.Fatalf("failed file blocked next demand: %+v", next)
	}
}

func TestUISnapshotCatalogCallerBaseline(t *testing.T) {
	const path = "/repo/config"
	first := liveDiffHighlightChunk("amber1:"+path, path, "")
	first.Deferred = true
	first.Review.Diff = ""
	first.CaptureOrder = 1
	first.Catalog = presentation.CatalogState{Before: "red", After: "blue"}
	first.Origin = presentation.Origin{Change: "amber1", Caller: "/root", Source: "mchanges apply"}
	second := first
	second.Key = "birch1:" + path
	second.CaptureOrder = 2
	second.Catalog = presentation.CatalogState{Before: "blue", After: "green"}
	second.Origin = presentation.Origin{Change: "birch1", Caller: "/root/worker", Source: "mchanges apply"}
	catalog := []presentation.Chunk{first, second}
	p := NewPane("/repo", diffrender.DarkTheme)
	p.PublishReview(presentation.ReviewView{Workspace: "/repo", Revision: 1, Publication: presentation.Publication{}.With(presentation.GroupCaptures(catalog))})

	p.SelectCaller("/root/worker")
	if !p.SelectFile(path) {
		t.Fatal("caller edit hidden by family net result")
	}
	if err := p.Paint(t.Context(), io.Discard, 110, 15); err != nil {
		t.Fatal(err)
	}
	req := p.PatchDemand("thread")
	if req == nil {
		t.Fatal("caller file is not loadable")
	}
	patches := slices.Clone(catalog)
	patches[0].Review = uisnapshot.RenderReviewFile(path, path, "red\n", "blue\n")
	patches[1].Review = uisnapshot.RenderReviewFile(path, path, "blue\n", "green\n")
	for i := range patches {
		patches[i].Deferred = false
	}
	p.ApplyPatch(*req, presentation.FilePatch{Captures: patches}, nil)
	if err := p.Paint(t.Context(), io.Discard, 110, 15); err != nil {
		t.Fatal(err)
	}

	assertRowsSnapshot(t, "catalog-caller-baseline", p.lines)
}

func TestCatalogRevertedFamilyFileKeepsBothCallerReceipts(t *testing.T) {
	const path = "/repo/settings"
	a := presentation.Chunk{Key: "amber1", CaptureOrder: 1, Deferred: true, Catalog: presentation.CatalogState{Before: "red", After: "blue"}, Origin: presentation.Origin{Change: "amber1", Caller: "/root"}}
	a.Review.BeforePath, a.Review.AfterPath = path, path
	b := a
	b.Key, b.Change, b.Caller, b.CaptureOrder = "birch1", "birch1", "/root/worker", 2
	b.Catalog.Before, b.Catalog.After = "blue", "red"
	p := NewPane("/repo", diffrender.DarkTheme)
	p.PublishReview(presentation.ReviewView{Workspace: "/repo", Revision: 1, Publication: presentation.Publication{}.With(presentation.GroupCaptures([]presentation.Chunk{a, b}))})
	if p.SelectFile(path) || len(p.navigation.Changes.Nodes) != 2 {
		t.Fatalf("reverted workspace file should be absent from Files, but present for both Changes: %+v", p.navigation.Changes.Nodes)
	}
	p.SelectCaller("/root/worker")
	if len(p.navigation.Matches) != 0 || len(p.navigation.Changes.Nodes) != 1 || p.navigation.Changes.Nodes[0].Change != "birch1" {
		t.Fatal("caller filtering lost attribution or invented a net change")
	}
}

func TestUISnapshotCatalogNavigatorCounts(t *testing.T) {
	const ws = "/repo"
	var chunks []presentation.Chunk
	for _, name := range []string{"a.go", "b.go", "c.go"} {
		path := ws + "/" + name
		chunk := liveDiffHighlightChunk(path, path, "")
		chunk.Review.Diff = ""
		chunk.Catalog = presentation.CatalogState{Before: "old", After: "new"}
		chunk.Deferred = true
		chunks = append(chunks, chunk)
	}
	p := NewPane(ws, diffrender.DarkTheme)
	p.PublishReview(presentation.ReviewView{Workspace: ws, Revision: 1, Publication: presentation.Publication{}.With(presentation.GroupCaptures(chunks))})
	// One patch fills the entire detail pane. The other two tree rows still
	// need their counts without retaining either source body.
	var treeReads int
	for range 6 {
		if err := p.Paint(t.Context(), io.Discard, 120, 10); err != nil {
			t.Fatal(err)
		}
		req := p.PatchDemand("thread")
		if req == nil {
			break
		}
		var patch presentation.FilePatch
		if req.CountsOnly {
			treeReads++
			patch.Counts = &diffmodel.Counts{Added: 20, Removed: 1}
		} else {
			body := uisnapshot.RenderReviewFile(req.Key, req.Key, "old\n", strings.Repeat("new\n", 20))
			patch.Net = &body
		}
		p.ApplyPatch(*req, patch, nil)
	}
	if treeReads != 2 || len(p.loaded) != 1 {
		t.Fatalf("tree requests %d, retained patches %d", treeReads, len(p.loaded))
	}
	assertRowsSnapshot(t, "catalog-navigator-counts", p.navigation.Render(p.files, p.rendering.Counts, p.view.Selected, 35, 5, p.theme))
}

func TestUISnapshotTurnReview(t *testing.T) {
	const path = "/repo/timeout"
	first := presentation.Chunk{Key: "amber1:" + path, Turn: "a", CaptureOrder: 1, Deferred: true,
		Catalog: presentation.CatalogState{Before: "10", After: "30"},
		Origin:  presentation.Origin{Change: "amber1", Caller: "/root"}}
	first.Review.BeforePath, first.Review.AfterPath = path, path
	second := first
	second.Turn, second.Key, second.Change, second.CaptureOrder = "b", "amber2:"+path, "amber2", 2
	second.Catalog = presentation.CatalogState{Before: "30", After: "10"}
	p := NewPane("/repo", diffrender.DarkTheme)
	p.PublishReview(presentation.ReviewView{Workspace: "/repo", Revision: 1,
		Publication: presentation.Publication{}.With(presentation.GroupCaptures([]presentation.Chunk{first, second})),
		Turns:       []presentation.Turn{{ID: "b", Number: 2, Prompt: "Restore the original timeout"}, {ID: "a", Number: 1, Prompt: "Increase timeout"}}})
	paint := func() {
		t.Helper()
		if err := p.Paint(t.Context(), io.Discard, 110, 15); err != nil {
			t.Fatal(err)
		}
	}
	paint()
	req := p.PatchDemand("thread")
	if req == nil || req.Turn != "b" || req.Key != second.Key {
		t.Fatalf("latest turn: %+v", req)
	}
	net := uisnapshot.RenderReviewFile(path, path, "30\n", "10\n")
	p.ApplyPatch(*req, presentation.FilePatch{Net: &net}, nil)
	paint()
	title, _ := p.Title()
	assertRowsSnapshot(t, "turn-review", append([]string{title}, p.lines...))
	p.Key("<")
	paint()
	p.ApplyPatch(*req, presentation.FilePatch{Net: &net}, nil)
	if older := p.PatchDemand("thread"); older == nil || older.Turn != "a" || older.Key != first.Key {
		t.Fatalf("older turn: %+v", older)
	}
	p.Key("A")
	paint()
	if len(p.navigation.Changes.Nodes) != 2 || p.visibleFiles != 0 {
		t.Fatal("net cancellation should retain both changes")
	}
	p.Key(">")
	paint()
	if p.turn != "b" {
		t.Fatal("expected latest turn")
	}
}
