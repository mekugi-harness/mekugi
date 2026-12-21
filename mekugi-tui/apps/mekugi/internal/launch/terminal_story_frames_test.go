package launch

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

type terminalStoryFrame struct {
	State string   `json:"state"`
	Draft string   `json:"draft"`
	Rows  []string `json:"rows"`
}

// The snapshot remains the regression assertion. This optional export supplies
// the same current renderer rows to the visual review catalog.
func writeTerminalStory(t *testing.T, snapshot, name string, columns int, frames []terminalStoryFrame) {
	t.Helper()
	dir := os.Getenv("MEKUGI_TERMINAL_STORY_DIR")
	if dir == "" {
		return
	}
	baseline, err := os.ReadFile(snapshot)
	if err != nil {
		t.Fatal(err)
	}
	story := struct {
		Snapshot     string               `json:"snapshot"`
		SnapshotHash string               `json:"snapshotHash"`
		Columns      int                  `json:"columns"`
		Frames       []terminalStoryFrame `json:"frames"`
	}{filepath.Base(snapshot), fmt.Sprintf("%x", sha256.Sum256(baseline)), columns, frames}
	data, err := json.MarshalIndent(story, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, name+".json"), append(data, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

type inlineFigureStoryCase struct {
	state   string
	payload string
	wants   []string
}

func inlineFigureStoryCases() []inlineFigureStoryCase {
	return []inlineFigureStoryCase{
		{state: "bar-zero", payload: `{"type":"bar","title":"Requests","items":[{"label":"Failed","value":0},{"label":"Passed","value":100}]}`, wants: []string{"100"}},
		{state: "bar-signed", payload: `{"type":"bar","title":"Change","items":[{"label":"Before","value":-20},{"label":"After","value":35}]}`, wants: []string{"-20"}},
		{state: "table-cjk", payload: `{"type":"table","title":"集計","columns":["都市","件数"],"rows":[["東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京東京Café",17]]}`, wants: []string{"17"}},
		{state: "table-narrow", payload: `{"type":"table","title":"Deployments","columns":["Region","Before","After"],"rows":[["Taipei",12,9]]}`, wants: []string{"After"}},
		{state: "trend-small-values", payload: `{"type":"trend","title":"Latency","labels":["Mon","Tue","Wed"],"series":[{"name":"API","values":[0.001,0.002,0.003]}]}`, wants: []string{"0.002"}},
		{state: "diagram-detail", payload: `{"type":"diagram","title":"Delivery","nodes":[{"id":"a","label":"Build","detail":"Compile sources"},{"id":"b","label":"Ship"}],"edges":[{"from":"a","to":"b"}]}`, wants: []string{"Compile sources"}},
		{state: "diagram-isolated", payload: `{"type":"diagram","title":"Delivery","nodes":[{"id":"a","label":"Build","detail":"Compile sources"},{"id":"b","label":"Ship"},{"id":"c","label":"Archive"}],"edges":[{"from":"a","to":"b"}]}`, wants: []string{"Isolated: Archive"}},
		{
			state:   "bar",
			payload: `{"version":1,"type":"bar","title":"Build Duration by Target","unit":"s","note":"Lower is better; measured on cold workspace checkout.","items":[{"label":"linux-x64","value":42},{"label":"macos-arm64","value":58},{"label":"windows-x64","value":91},{"label":"wasm32-wasi","value":19}]}`,
			wants:   []string{"Build Duration by Target (s)", "linux-x64", "42 s", "windows-x64", "91 s", "█"},
		},
		{
			state:   "table",
			payload: `{"version":1,"type":"table","title":"CI Build Matrix","unit":"s","note":"Median duration across the last 10 runs on main.","columns":["Target","Build","Test","Cache Hit"],"rows":[["linux-x64",42,18,true],["macos-arm64",58,24,true],["windows-x64",91,37,false]]}`,
			wants:   []string{"CI Build Matrix (s)", "| Target | Build | Test | Cache Hit |", "| linux-x64 | 42 | 18 | true |", "| windows-x64 | 91 | 37 | false |"},
		},
		{
			state:   "trend",
			payload: `{"version":1,"type":"trend","title":"API Latency by Release","unit":"ms","note":"Interactive comparison across canary and stable cohorts.","labels":["v1.0","v1.1","v1.2","v1.3","v1.4","v1.5"],"series":[{"name":"p50","values":[24,22,20,18,17,15]},{"name":"p95","values":[88,79,72,64,58,49]}]}`,
			wants:   []string{"API Latency by Release (ms)", "WebUI", "p50: 24 -> 15 ms", "p95: 88 -> 49 ms"},
		},
		{
			state:   "diagram",
			payload: `{"version":1,"type":"diagram","title":"Release Pipeline DAG","note":"Skip-layer edge allows docs-only fast-path.","nodes":[{"id":"build","label":"Build","detail":"Compile release artifacts"},{"id":"unit","label":"Unit Tests","detail":"Run parallel unit suites"},{"id":"e2e","label":"E2E Tests","detail":"Run browser smoke checks"},{"id":"ship","label":"Deploy","detail":"Promote verified image"}],"edges":[{"from":"build","to":"unit"},{"from":"build","to":"e2e"},{"from":"unit","to":"ship"},{"from":"e2e","to":"ship"},{"from":"build","to":"ship","label":"fast-path"}]}`,
			wants:   []string{"Release Pipeline DAG", "WebUI", "Build -> Unit Tests", "Build -> Deploy (fast-path)"},
		},
		{
			state:   "sources",
			payload: `{"version":1,"type":"bar","title":"Build times","unit":"s","items":[{"label":"Linux","value":8},{"label":"macOS","value":13}],"sources":[{"label":"Build logs","url":"https://example.org/ci/runs/42#build"},{"label":"Runner specs","url":"https://example.org/runners"}]}`,
			wants:   []string{"Build logs", "https://example.org/ci/runs/42#build", "Runner specs"},
		},
		{
			state:   "unsupported-v3",
			payload: `{"version":3,"type":"bar","title":"Future chart","items":[]}`,
			wants:   []string{"Figure: Future chart (unsupported schema v3)"},
		},
		{
			state:   "report-existing",
			payload: `{"version":1,"type":"report","title":"CI report","blocks":[{"type":"table","title":"Tests","columns":["Passed"],"rows":[[12]]},{"type":"bar","title":"Build","items":[{"label":"Linux","value":8}]}]}`,
			wants:   []string{"CI report", "Tests", "Passed", "12", "Build", "Linux"},
		},
		{
			state:   "malformed-nested",
			payload: `{"version":1,"type":"table","title":"Test matrix","columns":["Target"],"rows":[[{"unexpected":true}]]}`,
			wants:   []string{"Test matrix (invalid table cell)"},
		},
	}
}

func TestTerminalStoryFramesInlineFigures(t *testing.T) {
	cases := inlineFigureStoryCases()
	frames := make([]terminalStoryFrame, 0, len(cases))
	for _, tc := range cases {
		rendered := formatDirectFigure(tc.payload)
		for _, want := range tc.wants {
			if !strings.Contains(strings.Join(strings.Fields(rendered), " "), want) {
				t.Fatalf("%s frame missing %q:\n%s", tc.state, want, rendered)
			}
		}
		rows := strings.Split(rendered, "\n")
		for _, row := range rows {
			if n := ansi.StringWidth(row); n > directFigureWidth {
				t.Fatalf("%s frame line exceeds %d cols (%d): %q", tc.state, directFigureWidth, n, row)
			}
		}
		frames = append(frames, terminalStoryFrame{State: tc.state, Rows: rows})
		t.Logf("=== %s ===\n%s", tc.state, rendered)
	}
	if len(frames) != len(cases) {
		t.Fatalf("expected %d frames, got %d", len(cases), len(frames))
	}
}

func TestUISnapshotNativeInlineFigures(t *testing.T) {
	for _, tc := range inlineFigureStoryCases() {
		t.Run(tc.state, func(t *testing.T) {
			width := directFigureWidth
			if tc.state == "table-narrow" {
				width = 24
			}
			rows := strings.Split(renderFigure(projectedFigure(tc.payload), width), "\n")
			uisnapshot.AssertTerminal(t, filepath.Join("testdata", "snapshots", "native-inline-figure-"+tc.state+".txt"), rows, width)
		})
	}
}
