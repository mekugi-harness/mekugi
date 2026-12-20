package figureview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/charmbracelet/x/ansi"
)

func TestStepsWrapping(t *testing.T) {
	command := strings.Repeat("世界 👩‍💻é  ", 22) + "end"
	data, err := json.Marshal(map[string]any{"items": []map[string]string{{"title": "Run", "code": command}, {"title": "Check", "text": "Review", "diagnostic": "\x1b[31mfailed"}}})
	if err != nil {
		t.Fatal(err)
	}
	p := painter{Painter: &terminalui.Painter{}}
	for _, width := range []int{100, 76, 56, 40, 24} {
		rows := p.figureRows(&Figure{Heading: "Example", Kind: "steps", Frozen: string(data)}, width)
		var got strings.Builder
		for _, row := range rows {
			if ansi.StringWidth(row) > min(76, width) || strings.Contains(row, "\x1b") {
				t.Fatalf("width %d: %q", width, row)
			}
			if strings.HasPrefix(row, "  ") {
				part := row[2:]
				if strings.HasPrefix(part, "́") || strings.Count(part, "👩‍💻") != strings.Count(part, "💻") {
					t.Fatal(row)
				}
				got.WriteString(part)
			}
		}
		if got.String() != command || !strings.HasSuffix(strings.Join(rows, "\n"), "↓\n2. Check\nReview\n! failed") {
			t.Fatalf("%d: %q", width, rows)
		}
	}
}
