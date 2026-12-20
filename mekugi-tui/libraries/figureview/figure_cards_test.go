package figureview

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/charmbracelet/x/ansi"
)

func TestCardsReflow(t *testing.T) {
	const cluster = "👩🏽‍💻"
	title := strings.Repeat("漢"+cluster, 20)
	f := &Figure{Heading: "Tools", Kind: "cards", Frozen: `{"layout":"list","items":[{"title":"` + title + `","description":"safe\u001b[31m","links":[{"label":"Docs","url":"https://example.org/docs/long/path#part"}]}]}`}
	for _, width := range []int{100, 76, 56, 40, 24} {
		p := painter{Painter: &terminalui.Painter{}}
		lines := p.figureRows(f, width)
		for _, line := range lines {
			if ansi.StringWidth(line) > min(76, width) || strings.Contains(line, "\x1b") {
				t.Fatalf("%d: %q", width, line)
			}
		}
		all := strings.Join(lines, "")
		if !strings.Contains(all, title) || !strings.Contains(all, "https://example.org/docs/long/path#part") {
			t.Fatal(lines)
		}
	}
}

func TestCardsComparisonReflow(t *testing.T) {
	f := &Figure{Heading: "Models", Kind: "cards", Frozen: `{"layout":"compare","items":[{"title":"Pocket"},{"title":"Studio"},{"title":"Archive"}]}`}
	for width, columns := range map[int]int{76: 3, 56: 2, 40: 1, 24: 1} {
		p := painter{Painter: &terminalui.Painter{}}
		lines := p.figureRows(f, width)
		if strings.Count(lines[1], " │ ")+1 != columns || !strings.Contains(strings.Join(lines, ""), "Archive") {
			t.Fatal(lines)
		}
	}
}

func TestCardsInvalidReplay(t *testing.T) {
	for _, item := range []string{`{}`, `{"title":"A","links":[{"label":"Link","url":"http://example.org"}]}`, `{"title":"A","thumbnail":{"alt":""}}`} {
		f := &Figure{Kind: "cards", Frozen: `{"items":[` + item + `]}`}
		p := painter{Painter: &terminalui.Painter{}}
		if !strings.Contains(strings.Join(p.figureRows(f, 24), ""), "Invalid") {
			t.Fatal(item)
		}
	}
}
