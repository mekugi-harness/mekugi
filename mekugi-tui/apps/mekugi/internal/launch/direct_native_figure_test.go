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
