package terminalview

import (
	json "encoding/json/v2"
	"strconv"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestDiagramParallelEdges(t *testing.T) {
	f := &presentation.Figure{Kind: "diagram", Heading: "Flow", Frozen: `{"nodes":[{"id":"a","label":"Test"},{"id":"b","label":"Test","detail":"👩‍💻"},{"id":"c","label":"Wait"}],"edges":[{"from":"a","to":"b","label":"yes"},{"from":"a","to":"b","style":"dashed","label":"no"}]}`}
	got := strings.Join(new(Painter).figureRows(f, 90), "\n")
	if got != "Flow\n#1 Test → (yes) #2 Test\n#1 Test ⇢ (no) #2 Test\n#2 Test: 👩‍💻\nIsolated: #3 Wait" {
		t.Fatal(got)
	}
	f.Fallback = "cyclic diagram"
	if rows := diagramRows(f, 24); rows != nil {
		t.Fatal(rows)
	}
}

func TestDiagramDeepTree(t *testing.T) {
	var nodes []diagramNode
	var edges []diagramEdge
	for i := range 24 {
		id := strconv.Itoa(i)
		nodes = append(nodes, diagramNode{ID: id, Label: "編譯" + id, Detail: strings.Repeat("👩‍💻", 8)})
		if i > 0 {
			edges = append(edges, diagramEdge{From: strconv.Itoa(i - 1), To: id})
		}
	}
	raw, err := json.Marshal(map[string]any{"nodes": nodes, "edges": edges})
	if err != nil {
		t.Fatal(err)
	}
	rows := diagramRows(&presentation.Figure{Frozen: string(raw)}, 24)
	for _, row := range rows {
		if ansi.StringWidth(row) > 24 {
			t.Fatal(row)
		}
	}
	text := strings.Join(rows, "\n")
	if !strings.Contains(text, "[23]") || strings.Count(text, "👩‍💻") != 24*8 {
		t.Fatal(text)
	}
}
