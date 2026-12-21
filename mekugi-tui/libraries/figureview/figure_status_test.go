package figureview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/charmbracelet/x/ansi"
)

func TestStatusWidths(t *testing.T) {
	p := painter{Painter: &terminalui.Painter{}}
	label := strings.Repeat("界👩‍💻", 14)
	f := checkFigure(t, "Verification", "auto", "unknown", statusItem{Label: label, State: "unknown"})
	for _, width := range []int{76, 56, 40, 24} {
		lines := p.figureRows(f, width)
		if !strings.Contains(strings.Join(lines, ""), label) {
			t.Fatal(lines)
		}
		table := p.figureRows(typedFigure(), width)
		if width >= 40 {
			var cols [4]string
			for _, line := range table[3:] {
				for i, part := range strings.Split(strings.Trim(line, "|"), "|") {
					cols[i] += strings.TrimSpace(part)
				}
			}
			tableText := strings.Join(cols[:], "")
			if !strings.Contains(tableText, "https://example.org/42") || !strings.Contains(tableText, "favorable") {
				t.Fatal(table)
			}
		}
		plain := strings.NewReplacer("|", "", " ", "").Replace(strings.Join(table, ""))
		for _, want := range []string{"https://example.org/42", "favorable", "running", "passed"} {
			if width == 24 && !strings.Contains(plain, want) {
				t.Fatal(table)
			}
		}
		for _, line := range append(lines, table...) {
			if ansi.StringWidth(line) > width || strings.Count(line, "👩") != strings.Count(line, "👩‍💻") {
				t.Fatalf("%d: %q", width, line)
			}
		}
	}
	f.Frozen = strings.Replace(f.Frozen, `"aggregate":"unknown"`, `"aggregate":"passed"`, 1)
	if !strings.Contains(strings.Join(p.figureRows(f, 76), ""), "unsupported") {
		t.Fatal("accepted false success")
	}
}

func TestTypedTableCellAdmission(t *testing.T) {
	p := painter{Painter: &terminalui.Painter{}}
	const before = `{"columns":["Result"],"rows":[[`
	const after = `]]}`
	for _, raw := range []string{`{"kind":"status","state":"success"}`, `{"kind":"link","label":"Logs","url":"file:///tmp"}`, `{"kind":"value","value":3}`, `{"kind":"badge","label":" "}`, `[]`} {
		if lines := p.typedTableRows(before+raw+after, "CI", 76); lines != nil {
			t.Fatalf("%s: %v", raw, lines)
		}
	}
	for _, raw := range []string{"9007199254740993", "false", "null", "0"} {
		if lines := p.typedTableRows(before+raw+after, "CI", 76); !strings.Contains(strings.Join(lines, ""), raw) {
			t.Fatalf("%s: %v", raw, lines)
		}
	}
}

func checkFigure(t *testing.T, title, layout, aggregate string, items ...statusItem) *Figure {
	t.Helper()
	counts := map[string]int{"total": len(items), "passed": 0, "failed": 0, "running": 0, "pending": 0, "blocked": 0, "skipped": 0, "cancelled": 0, "unknown": 0}
	for _, item := range items {
		counts[item.State]++
	}
	data := map[string]any{"version": 1, "type": "status", "title": title, "layout": layout, "items": items, "counts": counts, "aggregate": aggregate}
	if layout == "summary" {
		data["meta"] = []string{"Attempt 2", "a605073"}
		data["links"] = []FigureSource{{Label: "Run", URL: "https://example.org/ci/42"}}
	}
	raw, err := json.Marshal(&data)
	if err != nil {
		t.Fatal(err)
	}
	return &Figure{Heading: title, Kind: "status", Frozen: string(raw), Fallback: "unsupported"}
}

func typedFigure() *Figure {
	return &Figure{Heading: "CI matrix", Kind: "table", Fallback: "invalid table cell", Frozen: `{"version":1,"type":"table","title":"CI matrix","columns":["Job","Result","Change","Logs"],"rows":[[{"kind":"badge","label":"Linux"},{"kind":"status","state":"passed"},{"kind":"value","value":-9,"unit":"s","interpretation":"favorable","delta":true,"better":"lower"},{"kind":"link","label":"Run","url":"https://example.org/42"}],["macOS",{"kind":"status","state":"running"},0,null]]}`}
}
