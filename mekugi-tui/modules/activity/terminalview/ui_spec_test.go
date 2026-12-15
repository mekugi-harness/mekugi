package terminalview

import (
	"fmt"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	shared "github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotInlineUIRepeatedEdits(t *testing.T) {
	first := fileChangeEntry(1, "Edit", diffmodel.ReviewUpdate, "release.json", 1, 1)
	second := fileChangeEntry(2, "Edit", diffmodel.ReviewUpdate, "release.json", 2, 1)
	first.Values[0].UISpec = &shared.UISpec{Version: 1, Root: "grid", Elements: map[string]shared.UIElement{
		"grid": {Type: "Table", Props: shared.UIProps{Columns: []string{"Stage", "Result"}, Rows: []shared.UIRow{{Cells: []string{"試験", "Waiting for the deployment window"}}}}},
	}}
	second.Values[0].UISpec = &shared.UISpec{Version: 1, Root: "preview", FallbackText: "Release diagram", Elements: map[string]shared.UIElement{
		"preview": {Type: "Mermaid"},
	}}
	var rows []string
	for _, theme := range []diffrender.Theme{diffrender.TerminalTheme, diffrender.DarkTheme, diffrender.LightTheme} {
		v := NewView()
		v.Conversation = true
		v.Painter.Theme = theme
		v.Update(&presentation.Publication{Entries: []presentation.Entry{first, second}}, Display{})
		feed := v.RenderConversation(34)
		rows = append(rows, feed.Lines...)
		rows = append(rows, "plain after edit")
	}
	uisnapshot.AssertTerminal(t, "testdata/snapshots/inline-ui-repeated-edits.txt", rows, 34)
}

func TestInlineUIFallbackAndTraversal(t *testing.T) {
	p := Painter{}
	spec := &shared.UISpec{Version: 1, Root: "root", FallbackText: "Diagram\x1b[2J\nsummary", Elements: map[string]shared.UIElement{
		"root": {Type: "Stack", Children: []string{"root", "missing", "leaf", "leaf"}},
		"leaf": {Type: "Text", Props: shared.UIProps{Body: "東京\x1b]52;c;unsafe\a"}},
	}}
	rows := p.inlineUI(spec, 32, false)
	if len(rows) != 4 || strings.Count(ansi.Strip(strings.Join(rows, "\n")), "東京") != 2 {
		t.Fatalf("bad cycle or repeated sibling handling: %q", rows)
	}
	for _, line := range rows {
		if strings.Contains(line, "unsafe") || strings.ContainsAny(line, "\n\a") || strings.Contains(line, "\x1b[2J") {
			t.Fatalf("unsafe row: %q", line)
		}
	}
	for _, kind := range []string{"version", "depth", "visits", "missing", "oversized", "wide grid"} {
		t.Run(kind, func(t *testing.T) {
			s := *spec
			s.Elements = map[string]shared.UIElement{"leaf": spec.Elements["leaf"]}
			switch kind {
			case "version":
				s.Root = "leaf"
				s.Version = 2
			case "depth":
				s.Root = "0"
				for i := range 34 {
					s.Elements[fmt.Sprint(i)] = shared.UIElement{Type: "Stack", Children: []string{fmt.Sprint(i + 1)}}
				}
				s.Elements["34"] = spec.Elements["leaf"]
			case "visits":
				s.Elements["root"] = shared.UIElement{Type: "Stack", Children: strings.Fields(strings.Repeat("leaf ", 257))}
			case "wide grid":
				cells := make([]shared.UIRow, 256)
				for i := range cells {
					cells[i].Cells = []string{"yes"}
				}
				s.Elements["root"] = shared.UIElement{Type: "Table", Props: shared.UIProps{Columns: []string{strings.Repeat("x", 1024)}, Rows: cells}}
			case "oversized":
				s.Elements["root"] = shared.UIElement{Type: "Text", Props: shared.UIProps{Body: strings.Repeat("a", 1<<20)}}
			}
			got := p.inlineUI(&s, 32, false)
			if len(got) != 1 || !strings.Contains(ansi.Strip(got[0]), "[WebUI] Diagram summary") {
				t.Fatalf("want compact fallback, got %q", got)
			}
		})
	}
}
