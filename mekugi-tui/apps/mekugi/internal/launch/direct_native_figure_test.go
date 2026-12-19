package launch

import (
	"fmt"
	"strings"
	"testing"
	"unicode/utf8"
)

func TestFormatDirectFigureBarAndTable(t *testing.T) {
	bar := formatDirectFigure(`{"version":1,"type":"bar","title":"Build times","unit":"s","items":[{"label":"Linux","value":8},{"label":"macOS","value":3}]}`)
	for _, want := range []string{"Build times (s)", "Linux", "8 s", "macOS", "3 s", "█"} {
		if !strings.Contains(bar, want) {
			t.Fatalf("bar output missing %q:\n%s", want, bar)
		}
	}

	table := formatDirectFigure(`{"version":1,"type":"table","title":"OS Matrix","columns":["OS","Seconds"],"rows":[["Linux",8],["macOS",3]]}`)
	for _, want := range []string{"OS Matrix", "| OS | Seconds |", "| Linux | 8 |", "| macOS | 3 |"} {
		if !strings.Contains(table, want) {
			t.Fatalf("table output missing %q:\n%s", want, table)
		}
	}
	piped := formatDirectFigure(`{"version":1,"type":"table","title":"Pipes","columns":["Expr","Val"],"rows":[["a|b",1]]}`)
	if !strings.Contains(piped, `| a\|b | 1 |`) {
		t.Fatalf("expected escaped pipe in table cell, got:\n%s", piped)
	}
}

func TestFormatDirectFigure12ItemsFits76Cols(t *testing.T) {
	var items []string
	for i := 1; i <= 12; i++ {
		items = append(items, fmt.Sprintf(`{"label":"Step %d","value":%d}`, i, i*5))
	}
	raw := fmt.Sprintf(`{"version":1,"type":"bar","title":"Pipeline","unit":"ms","items":[%s]}`, strings.Join(items, ","))
	out := formatDirectFigure(raw)
	if !strings.Contains(out, "Step 12") || !strings.Contains(out, "60 ms") {
		t.Fatalf("12-item bar missing final value:\n%s", out)
	}
	for _, line := range strings.Split(out, "\n") {
		if n := utf8.RuneCountInString(line); n > 76 {
			t.Fatalf("line exceeds 76 cols (%d): %q", n, line)
		}
	}
}

func TestFormatDirectFigureFallbacks(t *testing.T) {
	future := formatDirectFigure(`{"version":2,"type":"bar","title":"Future chart","items":[]}`)
	if !strings.Contains(future, "Future chart") || !strings.Contains(future, "v2") {
		t.Fatalf("unexpected future fallback: %q", future)
	}
	bad := formatDirectFigure(`{not-json`)
	if !strings.Contains(bad, "unavailable") {
		t.Fatalf("unexpected invalid fallback: %q", bad)
	}
}

func TestFormatDirectFigureTrendAndDiagram(t *testing.T) {
	trend := formatDirectFigure(`{"version":1,"type":"trend","title":"Latency","unit":"ms","labels":["Mon","Tue","Wed"],"series":[{"name":"p50","values":[12,11,9]},{"name":"p95","values":[40,36,28]}]}`)
	for _, want := range []string{"Latency (ms)", "WebUI", "p50: 12 -> 9 ms", "p95: 40 -> 28 ms"} {
		if !strings.Contains(trend, want) {
			t.Fatalf("trend output missing %q:\n%s", want, trend)
		}
	}
	diagram := formatDirectFigure(`{"version":1,"type":"diagram","title":"Flow","nodes":[{"id":"a","label":"Start"},{"id":"b","label":"Check"},{"id":"c","label":"Ship"}],"edges":[{"from":"a","to":"b"},{"from":"b","to":"c"},{"from":"a","to":"c","label":"skip"}]}`)
	for _, want := range []string{"Flow", "WebUI", "Start -> Check", "Start -> Ship (skip)"} {
		if !strings.Contains(diagram, want) {
			t.Fatalf("diagram output missing %q:\n%s", want, diagram)
		}
	}
	for _, out := range []string{trend, diagram} {
		for _, line := range strings.Split(out, "\n") {
			if n := utf8.RuneCountInString(line); n > 76 {
				t.Fatalf("line exceeds 76 cols (%d): %q", n, line)
			}
		}
	}
	badTrend := formatDirectFigure(`{"version":1,"type":"trend","title":"Bad","labels":["a","b"],"series":[{"name":"s","values":[1]}]}`)
	if !strings.Contains(badTrend, "mismatched") {
		t.Fatalf("expected mismatched series fallback, got %q", badTrend)
	}
}

func TestFormatDirectFigureDiagramIncludesIsolatedNodes(t *testing.T) {
	diagram := formatDirectFigure(`{"version":1,"type":"diagram","title":"Release","nodes":[{"id":"build","label":"Build"},{"id":"deploy","label":"Deploy"},{"id":"backup","label":"Backup"}],"edges":[{"from":"build","to":"deploy"}]}`)
	for _, want := range []string{"Build -> Deploy", "Isolated: Backup"} {
		if !strings.Contains(diagram, want) {
			t.Fatalf("diagram output missing %q:\n%s", want, diagram)
		}
	}
	for _, line := range strings.Split(diagram, "\n") {
		if n := utf8.RuneCountInString(line); n > 76 {
			t.Fatalf("line exceeds 76 cols (%d): %q", n, line)
		}
	}
}
