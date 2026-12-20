package figureview

import (
	"fmt"
	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestUISnapshotFigureMeasurements(t *testing.T) {
	for _, tc := range []struct{ name, kind, title, raw string }{
		{"metrics-strip", "metrics", "Run totals", `{"items":[{"label":"Tokens","value":150,"interpretation":"neutral"},{"label":"Time","unit":"ms","value":24,"interpretation":"neutral"}]}`},
		{"metrics-storage", "metrics", "Storage", `{"unit":"MB","items":[{"label":"Full","value":1200,"display":"1.2 GB","meter":{"max":1500},"interpretation":"neutral"},{"label":"Compact","value":600,"display":"600 MB","meter":{"max":1500},"interpretation":"neutral"}]}`},
		{"bars-grouped", "bar", "Models", `{"unit":"MB","labels":["Q4","Q8"],"series":[{"name":"Small","values":[600,900],"display":["600 MB","900 MB"],"interpretations":["neutral","neutral"]},{"name":"Large","values":[1200,1800],"display":["1.2 GB","1.8 GB"],"interpretations":["neutral","neutral"]}]}`},
		{"bars-signed", "bar", "Changes", `{"items":[{"label":"Cost","value":-6.1,"unit":"%","interpretation":"favorable"},{"label":"Time","value":2,"unit":"%","interpretation":"unfavorable"},{"label":"Size","value":0,"unit":"%","interpretation":"neutral"}]}`},
		{"ratings-matrix", "ratings", "Applications", `{"max":5,"criteria":["Speed","Cost"],"items":[{"label":"Studio","scores":[4,3]},{"label":"編輯器","scores":[5,2]}]}`},
		{"ratings-missing", "ratings", "Partial results", `{"max":5,"criteria":["Speed","Cost"],"items":[{"label":"Studio","scores":[0,null]}]}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := painter{Painter: &terminalui.Painter{}}
			var out strings.Builder
			for _, width := range []int{76, 56, 40, 24} {
				fmt.Fprintf(&out, "%d columns\n", width)
				for _, row := range p.figureRows(&Figure{Heading: tc.title, Kind: tc.kind, Frozen: tc.raw}, width) {
					if ansi.StringWidth(row) > width {
						t.Fatalf("%d: %q", width, row)
					}
					out.WriteString(row + "\n")
				}
			}
			uisnapshot.Assert(t, "testdata/snapshots/native-figure-measurements-"+tc.name+".txt", out.String())
		})
	}
}
