package launch

import (
	json "encoding/json/v2"
	"fmt"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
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
		if !strings.Contains(strings.Join(strings.Fields(table), " "), want) {
			t.Fatalf("table output missing %q:\n%s", want, table)
		}
	}
	piped := formatDirectFigure(`{"version":1,"type":"table","title":"Pipes","columns":["Expr","Val"],"rows":[["a|b",1]]}`)
	if !strings.Contains(strings.Join(strings.Fields(piped), " "), `| a|b | 1 |`) {
		t.Fatalf("expected literal pipe in table cell, got:\n%s", piped)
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
		if n := ansi.StringWidth(line); n > 76 {
			t.Fatalf("line exceeds 76 cols (%d): %q", n, line)
		}
	}
}

func TestFormatDirectFigureFallbacks(t *testing.T) {
	future := formatDirectFigure(`{"version":3,"type":"bar","title":"Future chart","items":[]}`)
	if !strings.Contains(future, "Future chart") || !strings.Contains(future, "v3") {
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
			if n := ansi.StringWidth(line); n > 76 {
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
		if n := ansi.StringWidth(line); n > 76 {
			t.Fatalf("line exceeds 76 cols (%d): %q", n, line)
		}
	}
}

func TestDirectCodeModeImageHasNoGenericToolRow(t *testing.T) {
	c := &directNativeConnection{mainThread: "main", items: make(map[string][]*directItemRecord), itemsByID: make(map[directItemKey]*directItemRecord)}
	raw := []byte(`{"type":"functionCallOutput","namespace":"functions","name":"image","id":"code-mode-image:call-1:0","output":"` + strings.Repeat("ab", 32) + `"}`)
	c.upsertWireItemLocked("main", "turn", raw, true)
	if len(c.items["main"]) != 0 {
		t.Fatal("image receipt became a generic tool row")
	}
}

const directFigureWidth = 76

func projectedFigure(raw string) presentation.Entry {
	c := &directNativeConnection{mainThread: "main", items: make(map[string][]*directItemRecord), itemsByID: make(map[directItemKey]*directItemRecord), threadCallers: map[string]string{"main": "/root"}}
	output, err := json.Marshal(raw)
	if err != nil {
		panic(err)
	}
	for _, complete := range []bool{false, true} {
		c.upsertWireItemLocked("main", "turn", []byte(`{"type":"functionCallOutput","namespace":"functions","name":"figure","id":"code-mode-figure:1","output":`+string(output)+"}"), complete)
	}
	return c.items["main"][0].entry
}
func renderFigure(entry presentation.Entry, width int) string {
	var p terminalview.Painter
	return strings.Join(p.Event(terminalview.Block{Value: entry.Values[0]}, width), "\n")
}
func formatDirectFigure(raw string) string {
	return renderFigure(projectedFigure(raw), directFigureWidth)
}

func TestIntelligentFigureTransport(t *testing.T) {
	const raw = `{"type":"ui","version":1,"state":{"value":2},"nodes":[{"kind":"Slider","props":{"label":"Workers","value":{"ref":"value"},"onChange":"value"}},{"kind":"Text","children":[{"kind":"Value","props":{"value":"Count: "}},{"kind":"Value","props":{"value":{"ref":"value"}}}]}]}`
	const fence = "```mekugi-view\n" + raw + "\n```"
	for _, test := range []struct {
		name  string
		child bool
		entry presentation.Entry
	}{
		{"figure", false, projectedFigure(raw)},
		{"delegate", true, presentation.Entry{Seq: 1, Agent: "/root/worker", Kind: "final", Text: fence, Restored: true}},
	} {
		t.Run(test.name, func(t *testing.T) {
			view := terminalview.NewView()
			view.Conversation, view.FeedOnly, view.ChildrenOnly = true, true, test.child
			view.Update(&presentation.Publication{Entries: []presentation.Entry{test.entry}}, terminalview.Display{MainCaller: "/root", Caller: test.entry.Agent})
			render := func() string { return ansi.Strip(strings.Join(view.Render(65, 12, view.Now()), "\n")) }
			if got := render(); !strings.Contains(got, "Count: 2") {
				t.Fatalf("initial projection:\n%s", got)
			}
			if !view.AnswerKey("\x1bi") || !view.AnswerKey("\x1b[C") {
				t.Fatal("cannot adjust projected control")
			}
			if got := render(); !strings.Contains(got, "Count: 3") {
				t.Fatalf("adjusted projection:\n%s", got)
			}
		})
	}
}

func TestFigureResize(t *testing.T) {
	for _, tc := range inlineFigureStoryCases() {
		entry := projectedFigure(tc.payload)
		for _, width := range []int{100, 76, 56, 40, 24, 18, 76} {
			out := renderFigure(entry, width)
			for _, line := range strings.Split(out, "\n") {
				if ansi.StringWidth(line) > min(width, 76) {
					t.Fatalf("%s exceeds %d: %q", tc.state, width, line)
				}
			}
			if tc.state == "trend-small-values" && !strings.Contains(out, "0.002") {
				t.Fatal(out)
			}
		}
	}
	for _, v := range []int{0, -100, 100} {
		out := formatDirectFigure(fmt.Sprintf(`{"type":"bar","items":[{"label":"Zero","value":0},{"label":"Other","value":%d}]}`, v))
		if strings.Contains(strings.Split(out, "\n")[1], "█") || strings.Contains(out, "█") != (v != 0) {
			t.Fatal(out)
		}
	}
}

func TestFigureTranscriptReflow(t *testing.T) {
	label := strings.Repeat("東京e\u0301", 30)
	entry := projectedFigure(fmt.Sprintf(`{"type":"bar","title":"Build","items":[{"label":%q,"value":-10}],"note":%q}`, label, strings.Repeat("x", 130)))
	view := terminalview.NewView()
	view.Conversation = true
	view.Update(&presentation.Publication{Entries: []presentation.Entry{entry}}, terminalview.Display{MainCaller: "/root"})
	for _, width := range []int{78, 58, 42, 26, 20, 78} {
		run := view.ConversationItem(0, 0, width, terminalview.ConversationThread{})
		var body strings.Builder
		for _, row := range run.Lines[1:] {
			if ansi.StringWidth(row) > width {
				t.Fatalf("%d: %q", width, row)
			}
			body.WriteString(strings.TrimPrefix(ansi.Strip(row), "┃ "))
		}
		text := body.String()
		if !strings.Contains(text, "-10") || !strings.Contains(text, label) || !strings.Contains(text, strings.Repeat("x", 130)) {
			t.Fatalf("%d: %q", width, text)
		}
	}
}

func TestFigureTranscriptCopyWrappedCell(t *testing.T) {
	const value = "first東京|second and thirdEND"
	entry := projectedFigure(fmt.Sprintf(`{"type":"table","columns":["Name","Count"],"rows":[[%q,987]]}`, value))
	for _, width := range []int{26, 20} {
		surface := figureSelectionSurface(entry, width)
		var startX, startY, endX, endY int
		for y, row := range surface.Rows {
			plain := ansi.Strip(row)
			if before, _, ok := strings.Cut(plain, "first"); ok {
				startX, startY = ansi.StringWidth(before), y
			}
			if before, _, ok := strings.Cut(plain, "END"); ok {
				endX, endY = ansi.StringWidth(before)+2, y
			}
		}
		if startY == 0 || endY <= startY {
			t.Fatalf("expected wrapped value at %d: %q", width, surface.Rows)
		}
		selection := terminalsession.NewSelection(surface, startX, startY)
		selection.Move(endX, endY, true)
		if got := selection.Text(); got != value {
			t.Errorf("%d: copied %q, want %q", width, got, value)
		}
		// The table serializer escapes the pipe only when copying multiple cells.
		table := terminalsession.NewSelection(surface, 0, 2)
		table.Move(width-1, len(surface.Rows)-1, true)
		want := "| Name | Count |\n| --- | --- |\n| first東京\\|second and thirdEND | 987 |"
		if got := table.Text(); got != want {
			t.Errorf("%d: copied table %q, want %q", width, got, want)
		}
	}
}

func figureSelectionSurface(entry presentation.Entry, width int) terminalsession.Surface {
	view := terminalview.NewView()
	view.Conversation = true
	view.Update(&presentation.Publication{Entries: []presentation.Entry{entry}}, terminalview.Display{MainCaller: "/root"})
	run := view.ConversationItem(0, 0, width, terminalview.ConversationThread{})
	surface := terminalsession.Surface{Rect: terminalsession.Rect{W: width, H: len(run.Lines)}}
	for _, line := range run.Lines {
		row, spans := terminalui.ExtractCopy(line)
		surface.Rows = append(surface.Rows, row)
		surface.CopySource = append(surface.CopySource, spans)
	}
	return surface
}

func TestFigureTranscriptCopyAcrossRepeatedLabels(t *testing.T) {
	entry := projectedFigure(`{"type":"table","columns":["Name"],"rows":[["Alice"],["Bob"]]}`)
	surface := figureSelectionSurface(entry, 20)
	var labels []int
	for y, row := range surface.Rows {
		if strings.Contains(ansi.Strip(row), "Name:") {
			labels = append(labels, y)
		}
	}
	if len(labels) != 2 {
		t.Fatalf("expected two record labels: %q", surface.Rows)
	}
	// The two-column transcript gutter precedes each Name label.
	drag := terminalsession.NewSelection(surface, 2, labels[0])
	drag.Move(5, labels[1], true)
	if got, want := drag.Text(), "| Name |\n| --- |\n| Alice |"; got != want {
		t.Fatalf("copied %q, want %q", got, want)
	}
	drag = terminalsession.NewSelection(surface, 2, labels[0])
	drag.Move(19, labels[1], true)
	if got, want := drag.Text(), "| Name |\n| --- |\n| Alice |\n| Bob |"; got != want {
		t.Fatalf("copied %q, want %q", got, want)
	}
}

func TestFrozenFigureRouting(t *testing.T) {
	for _, kind := range []string{"cards", "metrics", "ratings", "status", "steps", "pr", "timeline", "report", "table", "bar", "trend", "diagram"} {
		raw := fmt.Sprintf(`{"type":%q,"version":1,"title":"CI"}`, kind)
		figure := projectedFigure(raw).Values[0].Figure
		if figure.Frozen != raw || figure.Kind != kind || figure.Fallback == "" {
			t.Fatalf("%s: %+v", kind, figure)
		}
	}
	for _, link := range []string{"http://example.org/", "https://user@example.org/", "javascript:alert(1)", "https://example.org/\\u001b[0m"} {
		raw := fmt.Sprintf(`{"type":"bar","version":1,"title":"CI","items":[{"label":"A","value":1}],"sources":[{"label":"Test","url":"%s"}]}`, link)
		if got := formatDirectFigure(raw); !strings.Contains(got, "invalid source") {
			t.Fatal(got)
		}
	}
}

func TestFigureCopiesWrappedSourcesAndSignificantSpaces(t *testing.T) {
	const path = "reports/June  build.txt"
	const first = "https://example.org/releases/42?os=linux&arch=amd64#build"
	const second = "https://another.example/releases/43?os=linux&arch=amd64#build"
	entry := projectedFigure(fmt.Sprintf(`{"version":1,"type":"table","title":"CI","columns":["Path"],"rows":[["\u001b[31m%s\u001b[0m"]],"sources":[{"label":"First","url":%q},{"label":"Second","url":%q}]}`, path, first, second))
	for _, width := range []int{26, 42} {
		surface := figureSelectionSurface(entry, width)
		for _, want := range []string{path, first, second} {
			start, end := -1, -1
			var x0, x1 int
			for y, row := range surface.Rows {
				plain := ansi.Strip(row)
				if before, _, ok := strings.Cut(plain, want[:10]); ok && start < 0 {
					start, x0 = y, ansi.StringWidth(before)
				}
				if start >= 0 {
					if before, _, ok := strings.Cut(plain, want[len(want)-3:]); ok {
						end, x1 = y, ansi.StringWidth(before)+2
						break
					}
				}
			}
			if start < 0 || end < start {
				t.Fatalf("missing %s in %q", want, surface.Rows)
			}
			selection := terminalsession.NewSelection(surface, x0, start)
			selection.Move(x1, end, true)
			if got := selection.Text(); got != want {
				t.Errorf("width %d: copied %q, want %q", width, got, want)
			}
		}
	}
}

func TestFigureCopyWrappedStatusLinks(t *testing.T) {
	const link = "https://example.org/actions/runs/1234567890123456?job=linux#logs"
	for kind, raw := range map[string]string{
		"table":  `{"version":1,"type":"table","title":"CI","columns":["Logs","Job"],"rows":[[{"kind":"link","label":"Run","url":%q},"Build"]]}`,
		"status": `{"version":1,"type":"status","title":"CI","aggregate":"passed","items":[{"state":"passed","label":"Build"}],"counts":{"total":1,"passed":1,"failed":0,"running":0,"pending":0,"blocked":0,"skipped":0,"cancelled":0,"unknown":0},"links":[{"label":"Run","url":%q}]}`,
	} {
		entry := projectedFigure(fmt.Sprintf(raw, link))
		for _, width := range []int{26, 20} {
			surface := figureSelectionSurface(entry, width)
			start, end := -1, -1
			var x0, x1 int
			for y, row := range surface.Rows {
				plain := ansi.Strip(row)
				if before, _, ok := strings.Cut(plain, "https"); ok {
					start, x0 = y, ansi.StringWidth(before)
				}
				if before, _, ok := strings.Cut(plain, "logs"); ok {
					end, x1 = y, ansi.StringWidth(before)+3
				}
			}
			if start < 0 || end <= start {
				t.Errorf("%s at %d: expected wrapped URL in %q", kind, width, surface.Rows)
				continue
			}
			selection := terminalsession.NewSelection(surface, x0, start)
			selection.Move(x1, end, true)
			if got := selection.Text(); got != link {
				t.Errorf("%s at %d: copied %q, want %q", kind, width, got, link)
			}
		}
	}
}

func TestReportHistoryAndLiveProjection(t *testing.T) {
	const raw = `{"version":1,"type":"report","title":"Recorded","blocks":[{"type":"heading","text":"<b>記錄</b>"},{"type":"table","title":"Run","columns":["Target"],"rows":[["Linux"]]},{"type":"report"},{"type":"text","version":null,"text":"hidden"},{"type":"text","text":"Finished"}]}`
	output, err := json.Marshal(raw)
	if err != nil {
		t.Fatal(err)
	}
	wire := []byte(`{"type":"functionCallOutput","namespace":"functions","name":"figure","id":"code-mode-figure:1","output":` + string(output) + "}")
	live := projectedFigure(raw)
	for _, thread := range []string{"main", "delegate", "fork"} {
		c := &directNativeConnection{mainThread: "main", items: make(map[string][]*directItemRecord), itemsByID: make(map[directItemKey]*directItemRecord), threadCallers: map[string]string{"main": "/root", "delegate": "/root/check", "fork": "/root"}}
		c.upsertWireItemLocked(thread, "turn", wire, true)
		for _, width := range []int{76, 56, 40, 24} {
			got := renderFigure(c.items[thread][0].entry, width)
			if got != renderFigure(live, width) || !strings.Contains(got, "<b>記錄</b>") || !strings.Contains(got, "Linux") || strings.Count(got, "Report block unavailable") != 2 || !strings.HasSuffix(got, "Finished") {
				t.Fatalf("%s width %d: %s", thread, width, got)
			}
		}
	}
}

func TestFigureStepCopyPreservesCommand(t *testing.T) {
	const command = "printf  '長い名前 with  spaces' > results.txt\ncat results.txt"
	steps := fmt.Sprintf(`{"type":"steps","title":"Commands","items":[{"title":"Save","code":%q}]}`, command)
	for _, raw := range []string{`{"version":1,` + steps[1:], `{"version":1,"type":"report","title":"Example","blocks":[` + steps + `]}`} {
		entry := projectedFigure(raw)
		for _, width := range []int{24, 40, 76} {
			surface := figureSelectionSurface(entry, width)
			var startX, startY, endX, endY int
			for i, row := range surface.Rows {
				plain := ansi.Strip(row)
				if before, _, ok := strings.Cut(plain, "printf"); ok {
					startX, startY = ansi.StringWidth(before), i
				}
				if strings.TrimSpace(plain) != "" {
					endX, endY = ansi.StringWidth(strings.TrimRight(plain, " "))-1, i
				}
			}
			selection := terminalsession.NewSelection(surface, startX, startY)
			selection.Move(endX, endY, true)
			if got := selection.Text(); got != command {
				t.Errorf("width %d: copied %q, want %q", width, got, command)
			}
		}
	}
}

func TestFigureMetricUnitOverride(t *testing.T) {
	got := formatDirectFigure(`{"version":1,"type":"metrics","title":"Run","unit":"ms","items":[{"label":"Time","value":8,"interpretation":"neutral"},{"label":"Retries","value":2,"unit":"","interpretation":"neutral"}]}`)
	if !strings.Contains(got, "8 ms") || !strings.Contains(got, "Retries  2") || strings.Contains(got, "2 ms") {
		t.Fatal(got)
	}
}

func TestFigureHelpProjection(t *testing.T) {
	c := &directNativeConnection{
		mainThread:    "main",
		items:         make(map[string][]*directItemRecord),
		itemsByID:     make(map[directItemKey]*directItemRecord),
		threadCallers: map[string]string{"main": "/root"},
	}
	c.upsertWireItemLocked("main", "turn", []byte(`{"type":"functionCallOutput","namespace":"functions","name":"figure_help","id":"code-mode-figure-help:call-1","output":""}`), true)
	if len(c.items["main"]) != 1 {
		t.Fatalf("expected 1 projected entry, got %d", len(c.items["main"]))
	}
	entry := c.items["main"][0].entry
	if entry.Kind != "tool" || len(entry.Values) != 1 {
		t.Fatalf("unexpected entry: %+v", entry)
	}
	val := entry.Values[0]
	if val.Content.Kind != "op" || val.Content.Verb != "Checked" || val.Content.Label != "visualization capabilities" || !val.Exited {
		t.Fatalf("unexpected value: %+v", val)
	}
	got := ansi.Strip(renderFigure(entry, 76))
	if !strings.Contains(got, "Checked visualization capabilities") {
		t.Fatalf("expected rendered output to contain 'Checked visualization capabilities', got:\n%s", got)
	}
}
