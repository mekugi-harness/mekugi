package terminalview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func checkFigure(t *testing.T, title, layout, aggregate string, items ...prCheckItem) *figureview.Figure {
	t.Helper()
	counts := map[string]int{"total": len(items), "passed": 0, "failed": 0, "running": 0, "pending": 0, "blocked": 0, "skipped": 0, "cancelled": 0, "unknown": 0}
	for _, item := range items {
		counts[item.State]++
	}
	data := map[string]any{"version": 2, "type": "status", "title": title, "layout": layout, "items": items, "counts": counts, "aggregate": aggregate}
	if layout == "summary" {
		data["meta"] = []string{"Attempt 2", "a605073"}
		data["links"] = []figureview.FigureSource{{Label: "Run", URL: "https://example.org/ci/42"}}
	}
	raw, err := json.Marshal(&data)
	if err != nil {
		t.Fatal(err)
	}
	return &figureview.Figure{Heading: title, Kind: "status", Frozen: string(raw), Fallback: "unsupported"}
}

func typedFigure() *figureview.Figure {
	return &figureview.Figure{Heading: "CI matrix", Kind: "table", Fallback: "invalid table cell", Frozen: `{"version":2,"type":"table","title":"CI matrix","columns":["Job","Result","Change","Logs"],"rows":[[{"kind":"badge","label":"Linux"},{"kind":"status","state":"passed"},{"kind":"value","value":-9,"unit":"s","interpretation":"favorable","delta":true,"better":"lower"},{"kind":"link","label":"Run","url":"https://example.org/42"}],["macOS",{"kind":"status","state":"running"},0,null]]}`}
}

func TestUISnapshotNativeFigureStatus(t *testing.T) {
	build := prCheckItem{Label: "Build", State: "passed"}
	for name, f := range map[string]*figureview.Figure{
		"ci-passed":    checkFigure(t, "Release", "summary", "passed", build, prCheckItem{Label: "Tests", State: "passed"}),
		"ci-running":   checkFigure(t, "Release", "auto", "running", build, prCheckItem{Label: "Race tests", State: "running"}, prCheckItem{Label: "Publish", State: "pending"}),
		"ci-failed":    checkFigure(t, "Release", "summary", "failed", build, prCheckItem{Label: "Tests", State: "failed", Detail: "Timeout after 30s"}, prCheckItem{Label: "Publish", State: "blocked"}),
		"verification": checkFigure(t, "Verification", "list", "cancelled", build, prCheckItem{Label: "Signing", State: "unknown"}, prCheckItem{Label: "macOS", State: "cancelled"}, prCheckItem{Label: "Upload", State: "skipped"}),
		"confirmation": checkFigure(t, "OPS-42", "inline", "passed", prCheckItem{Label: "Updated", State: "passed"}),
		"typed-table":  typedFigure(),
	} {
		v := NewView()
		v.Conversation = true
		v.Update(&presentation.Publication{Entries: []presentation.Entry{{Seq: 1, Agent: "Main", Kind: "tool", Values: []presentation.Value{{Kind: "figure", Body: f.Heading, Figure: f}}}}}, Display{})
		frame := v.RenderConversation(76)
		uisnapshot.Assert(t, "testdata/snapshots/native-figure-status-"+name+".txt", strings.Join(frame.Lines, "\n")+"\n")
	}
}
