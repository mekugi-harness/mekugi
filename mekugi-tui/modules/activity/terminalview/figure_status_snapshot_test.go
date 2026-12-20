package terminalview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func checkFigure(t *testing.T, title, layout, aggregate string, items ...statusItem) *presentation.Figure {
	t.Helper()
	counts := map[string]int{"total": len(items), "passed": 0, "failed": 0, "running": 0, "pending": 0, "blocked": 0, "skipped": 0, "cancelled": 0, "unknown": 0}
	for _, item := range items {
		counts[item.State]++
	}
	data := map[string]any{"version": 2, "type": "status", "title": title, "layout": layout, "items": items, "counts": counts, "aggregate": aggregate}
	if layout == "summary" {
		data["meta"] = []string{"Attempt 2", "a605073"}
		data["links"] = []presentation.FigureSource{{Label: "Run", URL: "https://example.org/ci/42"}}
	}
	raw, err := json.Marshal(&data)
	if err != nil {
		t.Fatal(err)
	}
	return &presentation.Figure{Heading: title, Kind: "status", Frozen: string(raw), Fallback: "unsupported"}
}

func typedFigure() *presentation.Figure {
	return &presentation.Figure{Heading: "CI matrix", Kind: "table", Fallback: "invalid table cell", Frozen: `{"version":2,"type":"table","title":"CI matrix","columns":["Job","Result","Change","Logs"],"rows":[[{"kind":"badge","label":"Linux"},{"kind":"status","state":"passed"},{"kind":"value","value":-9,"unit":"s","interpretation":"favorable","delta":true,"better":"lower"},{"kind":"link","label":"Run","url":"https://example.org/42"}],["macOS",{"kind":"status","state":"running"},0,null]]}`}
}

func TestUISnapshotNativeFigureStatus(t *testing.T) {
	build := statusItem{Label: "Build", State: "passed"}
	for name, f := range map[string]*presentation.Figure{
		"ci-passed":    checkFigure(t, "Release", "summary", "passed", build, statusItem{Label: "Tests", State: "passed"}),
		"ci-running":   checkFigure(t, "Release", "auto", "running", build, statusItem{Label: "Race tests", State: "running"}, statusItem{Label: "Publish", State: "pending"}),
		"ci-failed":    checkFigure(t, "Release", "summary", "failed", build, statusItem{Label: "Tests", State: "failed", Detail: "Timeout after 30s"}, statusItem{Label: "Publish", State: "blocked"}),
		"verification": checkFigure(t, "Verification", "list", "cancelled", build, statusItem{Label: "Signing", State: "unknown"}, statusItem{Label: "macOS", State: "cancelled"}, statusItem{Label: "Upload", State: "skipped"}),
		"confirmation": checkFigure(t, "OPS-42", "inline", "passed", statusItem{Label: "Updated", State: "passed"}),
		"typed-table":  typedFigure(),
	} {
		v := NewView()
		v.Conversation = true
		v.Update(&presentation.Publication{Entries: []presentation.Entry{{Seq: 1, Agent: "Main", Kind: "tool", Values: []presentation.Value{{Kind: "figure", Body: f.Heading, Figure: f}}}}}, Display{})
		frame := v.RenderConversation(76)
		uisnapshot.Assert(t, "testdata/snapshots/native-figure-status-"+name+".txt", strings.Join(frame.Lines, "\n")+"\n")
	}
}
