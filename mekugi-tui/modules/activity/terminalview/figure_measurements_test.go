package terminalview

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestRetainedMeasurements(t *testing.T) {
	var p Painter
	for _, tc := range []struct{ kind, raw string }{
		{"bar", `{"labels":["A"],"series":[{"name":"Cost","values":[1],"interpretations":[]}]} `},
		{"metrics", `{"items":[{"label":"Cost","value":2,"interpretation":"neutral","meter":{"max":1}}]}`},
		{"ratings", `{"criteria":["Speed"],"max":5,"items":[{"label":"App","scores":[6]}]}`},
	} {
		rows := p.figureRows(&presentation.Figure{Kind: tc.kind, Frozen: tc.raw}, 40)
		if !strings.Contains(strings.Join(rows, " "), "Invalid") {
			t.Fatal(rows)
		}
	}
	const cluster = "👩🏽‍💻"
	label := strings.Repeat(cluster, 22)
	f := &presentation.Figure{Kind: "metrics", Frozen: `{"items":[{"label":"` + label + `","value":-6.1,"interpretation":"favorable"}]}`}
	rows := p.figureRows(f, 24)
	count := 0
	for _, row := range rows {
		if ansi.StringWidth(row) > 24 {
			t.Fatal(row)
		}
		count += strings.Count(row, cluster)
	}
	if count != 22 || !strings.Contains(strings.Join(rows, " "), "-6.1 favorable") {
		t.Fatal(rows)
	}
}
