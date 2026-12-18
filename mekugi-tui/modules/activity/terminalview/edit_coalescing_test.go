package terminalview

import (
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	shared "github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

// fileChangeEntry mirrors one settled native fileChange item for one file.
func fileChangeEntry(seq uint64, verb string, action diffmodel.ReviewAction, name string, added, removed int) presentation.Entry {
	path := "/repo/" + name
	value := presentation.Value{
		Content: activitymodel.Content{Kind: "op", Verb: verb, Label: fmt.Sprintf("%s +%d -%d", presentation.SourceCode(name), added, removed), Code: "@@ -1 +1 @@\n-old\n+new", Lang: "diff", Fenced: true},
		Source:  seq, Path: path, EditTarget: path, EditAction: action, Exited: true,
	}
	return presentation.Entry{Seq: seq, Agent: "Main", Kind: "tool", Restored: true, ItemComplete: true, Values: []presentation.Value{value}}
}

func TestUISnapshotConversationCoalescesSameFileEdits(t *testing.T) {
	v := NewView()
	v.Conversation = true
	v.Painter.Theme = diffrender.DarkTheme
	now := time.Date(2026, 12, 7, 11, 15, 0, 0, time.Local)
	v.Clock = func() time.Time { return now }
	failed := fileChangeEntry(8, "Edit", "", "fs_call.rs", 0, 0)
	failed.Values[0].Label, failed.Values[0].EditOutcome, failed.Values[0].Effect = presentation.SourceCode("fs_call.rs"), "failed", true
	primary := fileChangeEntry(9, "Edit", diffmodel.ReviewUpdate, "release.json", 1, 1)
	primary.Values[0].UISpec = &shared.UISpec{Version: 1, Root: "grid", Elements: map[string]shared.UIElement{
		"grid": {Type: "Table", Props: shared.UIProps{Columns: []string{"Stage", "Result"},
			Rows: []shared.UIRow{{Cells: []string{"試験", "Waiting for deployment"}}}}},
	}}
	fallback := fileChangeEntry(10, "Edit", diffmodel.ReviewUpdate, "release.json", 2, 1)
	fallback.Values[0].UISpec = &shared.UISpec{Version: 1, Root: "figure", FallbackText: "Release diagram", Elements: map[string]shared.UIElement{
		"figure": {Type: "FutureFigure"},
	}}
	entries := []presentation.Entry{
		{Seq: 1, Agent: "You", Kind: "user", Text: "Wire the fs calls", Observed: now},
		fileChangeEntry(2, "Create", diffmodel.ReviewAdd, "new.go", 9, 0),
		fileChangeEntry(3, "Edit", diffmodel.ReviewUpdate, "new.go", 2, 1),
		fileChangeEntry(4, "Edit", diffmodel.ReviewUpdate, "fs_call.rs", 1, 0),
		fileChangeEntry(5, "Edit", diffmodel.ReviewUpdate, "fs_call.rs", 3, 1),
		fileChangeEntry(6, "Edit", diffmodel.ReviewUpdate, "mod.rs", 1, 0),
		fileChangeEntry(7, "Edit", diffmodel.ReviewUpdate, "fs_call.rs", 7, 0),
		failed,
		primary,
		fallback,
	}
	v.Update(&presentation.Publication{Entries: entries}, Display{})
	feed := v.RenderConversation(100)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/conversation_coalesced_edits.txt", feed.Lines, 100)

	var edits []Block
	for _, run := range v.Runs {
		for _, block := range run.Blocks {
			if block.EditOperation() {
				edits = append(edits, block)
			}
		}
	}
	var got [][]uint64
	for _, block := range edits {
		var sources []uint64
		for _, member := range presentation.Originals(block.Value) {
			sources = append(sources, member.Source)
		}
		got = append(got, sources)
	}
	want := [][]uint64{{2, 3}, {4, 5}, {6}, {7}, {8}, {9}, {10}}
	if !slices.EqualFunc(got, want, slices.Equal) {
		t.Fatalf("coalesced members = %v, want %v", got, want)
	}
	if edits[0].RowVerb() != "Added" {
		t.Fatalf("created then edited file verb = %q", edits[0].RowVerb())
	}

	// The coalesced row opens every member invocation at its file.
	row := slices.Index(feed.Snippets, Snippet{Run: 4, Block: EditNavigationSnippet, Path: "/repo/fs_call.rs"})
	if row < 0 {
		t.Fatalf("coalesced row has no edit target: %v", feed.Snippets)
	}
	if detail := feed.DetailSelections(feed.Snippets[row : row+1])[0]; detail.Source != 4 || !slices.Equal(detail.Sources, []uint64{4, 5}) {
		t.Fatalf("coalesced detail = %+v", detail)
	}
	if row := slices.Index(feed.Snippets, Snippet{Run: 6, Block: EditNavigationSnippet, Path: "/repo/mod.rs"}); row < 0 ||
		len(feed.DetailSelections(feed.Snippets[row : row+1])[0].Sources) != 0 {
		t.Fatal("single edit gained member sources")
	}

	v.Expansion = 1
	expanded := strings.Join(v.RenderConversation(100).Lines, "\n")
	if count := strings.Count(ansi.Strip(expanded), "fs_call.rs"); count != 4 {
		t.Fatalf("expanded view rows for fs_call.rs = %d:\n%s", count, expanded)
	}
}
