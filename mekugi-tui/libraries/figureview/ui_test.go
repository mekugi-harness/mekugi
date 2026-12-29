package figureview

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func uiFixture(t *testing.T, name string) *Figure {
	t.Helper()
	raw, err := os.ReadFile("../../../testdata/" + name + ".json")
	if err != nil {
		t.Fatal(err)
	}
	var specimen struct {
		View jsontext.Value `json:"view"`
	}
	if err := json.Unmarshal(raw, &specimen); err != nil {
		t.Fatal(err)
	}
	return Parse(string(specimen.View))
}

func press(s *UIState, focus int, key string) bool {
	_, changed := s.Key(focus, key)
	return changed
}

func TestInteractiveMappedSeries(t *testing.T) {
	var state UIState
	rows, _ := state.Render(nil, uiFixture(t, "intelligent-ui-series"), 68, -1)
	body := ansi.Strip(strings.Join(rows, "\n"))
	for _, want := range []string{"Results", "Build", "Change", "-3", "5"} {
		if !strings.Contains(body, want) {
			t.Fatalf("missing %s: %s", want, body)
		}
	}
}

func TestInteractiveFilter(t *testing.T) {
	f := uiFixture(t, "intelligent-ui")
	var state UIState
	rows, positions := state.Render(nil, f, 68, -1)
	body := ansi.Strip(strings.Join(rows, "\n"))
	if len(positions) != 1 || !strings.Contains(rows[positions[0]], "Threshold") ||
		!strings.Contains(body, "2 at or above threshold") || strings.Count(body, "Tests") != 2 || strings.Contains(body, "Lint") {
		t.Fatalf("initial chart and table: %s", body)
	}
	if !strings.Contains(body, "| name  | before | after | change |") {
		t.Fatalf("expected name, before, after, change in authored order: %s", body)
	}
	frozen := state.Clone()
	if !press(&state, 0, "\x1b[C") || press(&state, 0, "\r") || press(&state, 1, "\x1b[C") {
		t.Fatal("slider did not own just its arrow keys")
	}
	rows, _ = state.Render(nil, f, 24, 0)
	body = ansi.Strip(strings.Join(rows, "\n"))
	if !strings.Contains(body, "15%") || !strings.Contains(body, "1 at or above threshold") || strings.Contains(body, "Tests") {
		t.Fatalf("resized filtered data: %s", body)
	}
	for _, row := range rows {
		if ansi.StringWidth(row) > 24 {
			t.Fatalf("overflow: %q", row)
		}
	}
	rows, _ = frozen.Render(nil, f, 76, -1)
	if !strings.Contains(strings.Join(rows, "\n"), "2 at or above threshold") {
		t.Fatal("selection shared a live edit")
	}
	for range 7 {
		if !press(&state, 0, "\x1b[C") {
			t.Fatal("slider stopped before its bound")
		}
	}
	rows, _ = state.Render(nil, f, 76, 0)
	if press(&state, 0, "\x1b[C") || strings.Count(strings.Join(rows, "\n"), "No matching rows") != 2 {
		t.Fatalf("slider bound: %q", rows)
	}
}

const controlsUI = `{"type":"ui","version":1,"title":"Release channels",
"state":{"channel":"Edge","mode":"All","notify":false,"tag":"test"},
"nodes":[
 {"kind":"Row","children":[
   {"kind":"Tabs","props":{"label":"Channel","options":["Edge","Stable"],"value":{"ref":"channel"},"onChange":"channel"}},
   {"kind":"Select","props":{"label":"Status","options":["All","Ready"],"value":{"ref":"mode"},"onChange":"mode"}}
 ]},
 {"kind":"Grid","props":{"columns":2},"children":[
   {"kind":"Toggle","props":{"label":"Notify","value":{"ref":"notify"},"onChange":"notify"}},
   {"kind":"Input","props":{"label":"Tag","value":{"ref":"tag"},"onChange":"tag"}}
 ]},
 {"kind":"Button","props":{"onClick":"tag","next":""},"children":[{"kind":"Value","props":{"value":"Clear tag"}}]},
 {"kind":"Details","props":{"label":"Notes"},"children":[
   {"kind":"Markdown","children":[{"kind":"Value","props":{"value":"Version **ready** for review."}}]},
   {"kind":"Button","props":{"label":"Restore","onClick":"tag","next":"release"}}
 ]},
 {"kind":"Text","children":[
   {"kind":"Value","props":{"value":{"op":"?:","args":[{"ref":"notify"},"Watching ","Selected "]}}},
   {"kind":"Value","props":{"value":{"op":"+","args":[{"ref":"channel"},{"op":"+","args":[" / ",{"ref":"tag"}]}]}}}
 ]}
]}`

func TestInteractiveControls(t *testing.T) {
	var state UIState
	f := Parse(controlsUI)
	rows, at := state.Render(nil, f, 76, -1)
	if len(at) != 6 || at[0] != at[1] || at[2] != at[3] || press(&state, 6, "\r") {
		t.Fatalf("closed controls: %v %q", at, rows)
	}
	if !press(&state, 0, "\x1b[D") || !press(&state, 1, "\x1b[C") || !press(&state, 2, " ") ||
		!press(&state, 4, "\r") || !press(&state, 3, "新") || !press(&state, 3, "e") || !press(&state, 3, "\u0301") || !press(&state, 3, "\x7f") {
		t.Fatal("local control update failed")
	}
	rows, at = state.Render(nil, f, 36, 3)
	if at[0] >= at[1] || !strings.Contains(rows[at[1]], "Ready") || !strings.Contains(rows[at[3]], "新") ||
		!strings.Contains(rows[len(rows)-1], "Watching Stable / 新") || press(&state, 3, "\x1b[C") {
		t.Fatalf("stacked controls: %v %q", at, rows)
	}
	if !press(&state, 5, "\r") || !press(&state, 6, "\r") {
		t.Fatal("open disclosure did not reveal nested control")
	}
	rows, at = state.Render(nil, f, 60, 6)
	if !strings.Contains(rows[at[6]], "Restore") || !strings.Contains(rows[len(rows)-1], "Stable / release") {
		t.Fatalf("nested control: %q", rows)
	}
	if !press(&state, 5, "\r") || press(&state, 6, "\r") {
		t.Fatal("hidden disclosure still focusable")
	}
	if _, at = state.Render(nil, Parse(strings.Replace(controlsUI, "Notify", "Watch", 1)), 60, -1); len(at) != 6 {
		t.Fatal("replacement retained disclosure")
	}
}

func TestInteractiveProjectionIsAtomic(t *testing.T) {
	f := Parse(`{"type":"ui","version":1,"state":{"n":1},"bindings":[
	 ["rows",[{"v":4},{"v":8}]],
	 ["ratios",{"op":"map","args":[{"ref":"rows"},"r",{"ratio":{"op":"/","args":[{"op":"get","args":[{"ref":"r"},"v"]},{"ref":"n"}]}}]}]
	],"nodes":[
	 {"kind":"Slider","props":{"value":{"ref":"n"},"onChange":"n","max":3}},
	 {"kind":"Table","props":{"data":{"ref":"ratios"},"columns":["ratio"]}},
	 {"kind":"Metric","props":{"label":"First","unit":"ms","value":{"op":"get","args":[{"op":"get","args":[{"ref":"ratios"},0]},"ratio"]}}}
	]}`)
	var state UIState
	initial, _ := state.Render(nil, f, 56, 0)
	if press(&state, 0, "\x1b[D") || !press(&state, 0, "\x1b[C") {
		t.Fatalf("invalid change displaced original: %q", initial)
	}
	rows, _ := state.Render(nil, f, 56, 0)
	if !strings.Contains(rows[len(rows)-1], "2 ms") || !strings.Contains(strings.Join(rows, "\n"), "ratio") {
		t.Fatalf("map and indexed result: %q", rows)
	}
}

func TestInteractiveUntrustedContent(t *testing.T) {
	f := Parse(`{"type":"ui","version":1,"nodes":[
	{"kind":"Markdown","children":[{"kind":"Value","props":{"value":"[local](/tmp/local.txt)"}}]},
	{"kind":"Value","props":{"value":"x\u001b]52;c;secret\u0007y"}},
	{"kind":"BarChart","props":{"x":"name","y":"duration","unit":"ms","data":[{"name":"task","duration":12}]}}
	]}`)
	deny := func(target string) bool {
		t.Fatalf("view asked to resolve a host target: %q", target)
		return false
	}
	rows := Render(&terminalui.Painter{FileLink: deny, ActionLink: deny, DeferFileLinks: true}, f, 60)
	painted := strings.Join(rows, "\n")
	if strings.Contains(painted, "\x1b]") || !strings.Contains(painted, "xy") || !strings.Contains(painted, "12 ms") {
		t.Fatalf("unsafe display: %q", rows)
	}
}

func TestInteractiveRejected(t *testing.T) {
	bindings := []string{`["s0","abcdefgh"]`}
	for i := 1; i < 24; i++ {
		bindings = append(bindings, fmt.Sprintf(`["s%d",{"op":"+","args":[{"ref":"s%d"},{"ref":"s%d"}]}]`, i, i-1, i-1))
	}
	rows := strings.Repeat("1,", 256) + "1"
	deep := strings.Repeat("[", 72) + "1" + strings.Repeat("]", 72)
	for name, fields := range map[string]string{
		"expanded unit":     `"bindings":[["rows",[` + strings.Repeat(`{"x":"a","v":1},`, 255) + `{"x":"b","v":2}]]],"nodes":[{"kind":"BarChart","props":{"x":"x","y":"v","unit":"` + strings.Repeat("t", 4096) + `","data":{"ref":"rows"}}}]`,
		"dynamic setter":    `"state":{"n":1},"nodes":[{"kind":"Button","props":{"label":"Go","onClick":{"op":"+","args":["","n"]},"next":2}}]`,
		"invalid column":    `"nodes":[{"kind":"Table","props":{"data":[{"x":1}],"columns":["","x"]}}]`,
		"bad labels":        `"state":{"n":1},"nodes":[{"kind":"Tabs","props":{"value":{"ref":"n"},"onChange":"n","options":[1,2],"labels":["First"]}}]`,
		"bad condition":     `"nodes":[{"kind":"If","props":{"test":true},"children":[{"kind":"Text"},{"kind":"Text"},{"kind":"Text"}]}]`,
		"missing condition": `"nodes":[{"kind":"If","children":[{"kind":"Divider"},{"kind":"Divider"}]}]`,
		"unknown":           `"nodes":[{"kind":"Future"}]`,
		"deep":              `"nodes":[{"kind":"Value","props":{"value":` + deep + `}}]`,
		"bad arity":         `"nodes":[{"kind":"Value","props":{"value":{"op":"+","args":[1]}}}]`,
		"foreign target":    `"nodes":[{"kind":"Button","props":{"label":"Go","onClick":"missing","next":1}}]`,
		"hidden target":     `"state":{"n":1},"nodes":[{"kind":"Text","children":[{"kind":"Button","props":{"label":"Go","onClick":"n","next":2}}]}]`,
		"mismatched target": `"state":{"n":1,"m":2},"nodes":[{"kind":"Slider","props":{"value":{"ref":"n"},"onChange":"m"}}]`,
		"too many rows":     `"bindings":[["x",[` + rows + `]]],"nodes":[{"kind":"Divider"}]`,
		"nested map":        `"bindings":[["x",{"op":"map","args":[[],"a",{"op":"filter","args":[[],"b",true]}]}]],"nodes":[{"kind":"Divider"}]`,
		"exponential":       `"bindings":[` + strings.Join(bindings, ",") + `],"nodes":[{"kind":"Divider"}]`,
		"wrong template":    `"nodes":[{"kind":"Cards","children":[{"kind":"Repeat","props":{"as":"r","data":[1]},"children":[{"kind":"Text"}]}]}]`,
		"nested template":   `"nodes":[{"kind":"Repeat","props":{"as":"r","data":[1]},"children":[{"kind":"Stack","children":[{"kind":"Repeat","props":{"as":"s","data":[1]},"children":[{"kind":"Value","props":{"value":{"ref":"s"}}}]}]}]}]`,
		"remote image":      `"nodes":[{"kind":"Image","props":{"alt":"x","src":"https://example.org/x.png"}}]`,
	} {
		t.Run(name, func(t *testing.T) {
			var s UIState
			f := Parse(`{"type":"ui","version":1,` + fields + "}")
			painted, at := s.Render(nil, f, 60, -1)
			if len(at) != 0 || press(&s, 0, "\r") || strings.Join(painted, "") != "View unavailable" {
				t.Fatalf("bad view accepted: %v %q", at, painted)
			}
		})
	}
}

func TestUISnapshotInteractiveControls(t *testing.T) {
	for _, tc := range []struct {
		name         string
		theme        diffrender.Theme
		width, focus int
	}{
		{"wide", diffrender.DarkTheme, 76, -1}, {"narrow", diffrender.LightTheme, 32, 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var s UIState
			rows, _ := s.Render(&terminalui.Painter{Theme: tc.theme}, Parse(controlsUI), tc.width, tc.focus)
			uisnapshot.AssertTerminal(t, "testdata/snapshots/ui-controls-"+tc.name+".txt", append(rows, "Next reply"), tc.width)
		})
	}
	t.Run("preview", func(t *testing.T) {
		rows := Render(nil, Parse(controlsUI), 48)
		uisnapshot.AssertTerminal(t, "testdata/snapshots/ui-controls-preview.txt", append(rows, "Next reply"), 48)
	})
}

func TestUISnapshotInteractiveContent(t *testing.T) {
	f := Parse(`{"type":"ui","version":1,"nodes":[
	 {"kind":"Stack","children":[
	    {"kind":"Heading","children":[{"kind":"Value","props":{"value":"Run history"}}]},
	    {"kind":"Badge","children":[{"kind":"Value","props":{"value":"verified"}}]},
	    {"kind":"LineChart","props":{"title":"Latency","data":[{"day":"Mon","ms":8},{"day":"Tue","ms":13},{"day":"Wed","ms":10}],"x":"day","y":"ms","unit":"ms"}},
	    {"kind":"Divider"},
	    {"kind":"Code","children":[{"kind":"Value","props":{"value":"fn retry() {}"}}]},
	    {"kind":"Diff","props":{"before":"timeout = 5","after":"timeout = 10"}},
	    {"kind":"Image","props":{"alt":"Trace screenshot","src":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="}},
	    {"kind":"Display","props":{"type":"steps","version":1,"title":"Next steps","items":[{"title":"Check","text":"Measure again"}]}}
	 ]}
	]}`)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/ui-content.txt", append(Render(nil, f, 52), "Next reply"), 52)
}

func TestInteractiveReconcile(t *testing.T) {
	const start = `{"type":"ui","version":1,"state":{"radius":4},"nodes":[
		{"kind":"Pending","props":{"for":"Toggle"}},
		{"kind":"Slider","props":{"label":"Radius","value":{"ref":"radius"},"onChange":"radius"}}
	]}`
	const next = `{"type":"ui","version":1,"state":{"radius":4,"show":true},"nodes":[
		{"kind":"Toggle","props":{"label":"Area","value":{"ref":"show"},"onChange":"show"}},
		{"kind":"Slider","props":{"label":"Radius","value":{"ref":"radius"},"onChange":"radius"}},
		{"kind":"Math","props":{"tex":{"op":"+","args":["r = ",{"ref":"radius"}]}}}
	]}`
	var state UIState
	_, positions := state.Render(nil, Parse(start), 52, -1)
	if len(positions) != 1 || !press(&state, 0, "\x1b[C") {
		t.Fatal("draft control unavailable")
	}
	selection := state.Clone()
	f := Parse(next)
	focus := state.Reconcile(f, 0)
	rows, at := state.Render(nil, f, 52, focus)
	if focus != 1 || len(at) != 2 || !strings.Contains(rows[at[1]], "› Radius") || !strings.Contains(rows[at[0]], "[x] Area") || !strings.Contains(rows[len(rows)-1], "r = 5") {
		t.Fatalf("state or focus moved: %q", rows)
	}
	if !press(&state, focus, "\x1b[C") {
		t.Fatal("control stopped after reconciliation")
	}
	rows, at = selection.Render(nil, Parse(start), 52, -1)
	if len(at) != 1 || !strings.Contains(rows[at[0]], "5") {
		t.Fatalf("selection followed a later edit: %q", rows)
	}
}

func TestReconcileRecoversIndependentEdits(t *testing.T) {
	const program = `{"type":"ui","version":1,"state":{"discount":10,"duration":1},"nodes":[
		{"kind":"Slider","props":{"label":"Discount","value":{"ref":"discount"},"onChange":"discount"}},
		{"kind":"Slider","props":{"label":"Duration","value":{"ref":"duration"},"onChange":"duration"}}`
	var state UIState
	state.Render(nil, Parse(program+"]}"), 52, -1)
	if !press(&state, 0, "\x1b[C") || !press(&state, 1, "\x1b[D") {
		t.Fatal("missing draft sliders")
	}
	next := Parse(program + `,{"kind":"Value","props":{"value":{"op":"/","args":[{"ref":"discount"},{"ref":"duration"}]}}}]}`)
	focus := state.Reconcile(next, 0)
	rows, at := state.Render(nil, next, 52, focus)
	if focus != 0 || len(at) != 2 || !strings.Contains(rows[at[0]], "11") || !strings.Contains(rows[len(rows)-1], "11") {
		t.Fatalf("independent discount lost after division by zero: %q", rows)
	}
}

func TestInteractiveCardExpansion(t *testing.T) {
	for _, count := range []int{254, 255} {
		data := strings.Repeat(`"job",`, count-1) + `"job"`
		f := Parse(`{"version":1,"type":"ui","state":{"all":false},"nodes":[
		{"kind":"Toggle","props":{"value":{"ref":"all"},"onChange":"all"}},
		{"kind":"Cards","children":[{"kind":"Repeat",
		 "props":{"as":"r","data":{"op":"?:","args":[{"ref":"all"},[` + data + `],[]]}},
		 "children":[{"kind":"Card","props":{"title":{"ref":"r"}}}]}]}]}`)
		var state UIState
		rows, at := state.Render(nil, f, 68, -1)
		if len(at) != 1 || !strings.Contains(strings.Join(rows, "\n"), "No matching rows") {
			t.Fatalf("unusable empty list: %q", rows)
		}
		changed := press(&state, 0, " ")
		after, _ := state.Render(nil, f, 68, -1)
		if count == 254 {
			if !changed || strings.Count(strings.Join(after, "\n"), "job") != count {
				t.Fatalf("rejected %d cards", count)
			}
		} else if changed || strings.Join(after, "\n") != strings.Join(rows, "\n") {
			t.Fatal("oversized expansion changed the last good frame")
		}
	}
}

func TestInteractiveSchedule(t *testing.T) {
	f := uiFixture(t, "intelligent-ui-cards")
	var s UIState
	rows, at := s.Render(nil, f, 76, -1)
	if len(at) != 2 || !strings.Contains(rows[at[1]], "Use Parallel") {
		t.Fatalf("missing action on the second card: %v\n%s", at, strings.Join(rows, "\n"))
	}
	check := func(rows []string, terms ...string) {
		t.Helper()
		body := ansi.Strip(strings.Join(rows, "\n"))
		for _, term := range terms {
			if !strings.Contains(body, term) {
				t.Errorf("missing %q:\n%s", term, body)
			}
		}
	}
	check(rows, "11 min · Ready", "failed", "Using Standard")
	if !press(&s, 1, "\r") {
		t.Fatal("second card rejected")
	}
	rows, _ = s.Render(nil, f, 76, 1)
	check(rows, "7 min · Ready", "passed", "Using Parallel")
	if !press(&s, 0, "\r") {
		t.Fatal("first card rejected")
	}
	rows, _ = s.Render(nil, f, 76, 0)
	check(rows, "11 min · Ready", "failed", "Using Standard")
}

func TestUISnapshotInteractiveSchedule(t *testing.T) {
	f := uiFixture(t, "intelligent-ui-cards")
	for _, width := range []int{32, 76} {
		t.Run(fmt.Sprint(width), func(t *testing.T) {
			var s UIState
			rows, _ := s.Render(&terminalui.Painter{Theme: diffrender.DarkTheme}, f, width, 1)
			uisnapshot.AssertTerminal(t, fmt.Sprintf("testdata/snapshots/ui-schedule-%d.txt", width), append(rows, "Next reply"), width)
		})
	}
}

func TestInteractivePanels(t *testing.T) {
	f := uiFixture(t, "intelligent-ui-panels")
	var s UIState
	render := func(count int, visible, hidden string) {
		t.Helper()
		rows, positions := s.Render(nil, f, 66, -1)
		body := ansi.Strip(strings.Join(rows, "\n"))
		if len(positions) != count || !strings.Contains(body, visible) || strings.Contains(body, hidden) {
			t.Fatalf("expected %d controls, %q not %q: %v\n%s", count, visible, hidden, positions, body)
		}
	}
	render(2, "[Daily totals]", "Measuring rainfall")
	if !press(&s, 1, "\x1b[C") {
		t.Fatal("select rejected a numeric choice")
	}
	render(3, "20 mm or more", "Mon")
	if pos, ok := s.Key(0, "\x1b[C"); !ok || pos != 0 {
		t.Fatal("changing tabs lost focus")
	}
	render(2, "Measuring rainfall", "Show all days")
	if pos, ok := s.Key(1, "\r"); !ok || pos != -1 {
		t.Fatal("hidden button handed focus to another control")
	}
	render(3, "Show all days", "Mon")
	if !press(&s, 2, "\r") {
		t.Fatal("reset rejected")
	}
	render(2, "All days", "Show all days")
}

func TestUISnapshotInteractivePanels(t *testing.T) {
	f := uiFixture(t, "intelligent-ui-panels")
	var s UIState
	p := &terminalui.Painter{Theme: diffrender.DarkTheme}
	rows, _ := s.Render(p, f, 64, 1)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/ui-panels-totals.txt", append(rows, "Next reply"), 64)
	press(&s, 0, "\x1b[C")
	rows, _ = s.Render(p, f, 32, 0)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/ui-panels-method.txt", append(rows, "Next reply"), 32)
}

func TestInteractiveFilteredChecks(t *testing.T) {
	f := uiFixture(t, "intelligent-ui-filter")
	var state UIState
	render := func() string {
		rows, _ := state.Render(nil, f, 68, -1)
		return ansi.Strip(strings.Join(rows, "\n"))
	}
	if before := render(); !strings.Contains(before, "1/2 passed") || !strings.Contains(before, "failed") {
		t.Fatalf("initial list: %s", before)
	}
	// Open the second row. Filtering out the first must retain the right
	// disclosure and recalculate the status for only the remaining row.
	if !press(&state, 2, "\r") || !press(&state, 0, " ") {
		t.Fatal("unable to filter builds")
	}
	if after := render(); !strings.Contains(after, "Use main") || strings.Contains(after, "dev") || !strings.Contains(after, "passed") {
		t.Fatalf("filtered list: %s", after)
	}
	if pos, changed := state.Key(3, "x"); !changed || pos != 1 || !strings.Contains(render(), "No matching rows") {
		t.Fatalf("empty status or input at wrong position (%d): %s", pos, render())
	}
	if pos, changed := state.Key(1, "\x7f"); !changed || pos != 3 || !strings.Contains(render(), "Use main") {
		t.Fatalf("clearing filter did not restore the list (%d): %s", pos, render())
	}
}

func TestUIChecklistSourcesResolvedRefsAndHostActions(t *testing.T) {
	raw := `{"version":1,"type":"ui","nodes":[
		{"kind":"Checklist","props":{"title":"Checks","items":["Run tests",{"label":"Sign","checked":true,"detail":"GPG"}]}},
		{"kind":"Sources","props":{"items":[{"label":"Spec","url":"https://example.com/spec"},{"label":"Main","path":"src/main.rs","line":12}]}},
		{"kind":"Diff","props":{"title":"src/main.rs","changeId":"a1","diff":"@@ -1 +1 @@\n-old\n+new"}},
		{"kind":"Code","props":{"path":"src/main.rs","lines":"1-2","text":"fn main() {}"}},
		{"kind":"Image","props":{"src":"/tmp/shot.png","alt":"Shot"}},
		{"kind":"Button","props":{"label":"Open file","action":{"kind":"open_file","args":["src/main.rs",12]}}}
	]}`
	f := Parse(raw)
	if f == nil {
		t.Fatal("expected parsed figure")
	}
	var state UIState
	rows, positions := state.Render(nil, f, 76, 0)
	rendered := strings.Join(rows, "\n")
	for _, want := range []string{"1/2 done", "[ ] Run tests", "[x] Sign", "Sources:", "fn main() {}", "Image: Shot", "[ Open file ]"} {
		if !strings.Contains(rendered, want) {
			t.Fatalf("missing %q in rendered output:\n%s", want, rendered)
		}
	}
	if len(positions) != 3 {
		t.Fatalf("expected 3 interactive controls (2 checklist items + 1 button), got %d", len(positions))
	}
	nextFocus, changed := state.Key(0, " ")
	if !changed || nextFocus != 0 {
		t.Fatalf("expected checklist toggle to succeed, got focus=%d changed=%v", nextFocus, changed)
	}
	rows, _ = state.Render(nil, f, 76, 0)
	if !strings.Contains(strings.Join(rows, "\n"), "2/2 done") {
		t.Fatalf("expected 2/2 done after toggle:\n%s", strings.Join(rows, "\n"))
	}
	_, changed = state.Key(2, "\r")
	if !changed {
		t.Fatal("expected host action button to handle Enter")
	}
	action := state.TakeAction()
	if action == nil || action.Kind != "open_file" || len(action.Args) != 2 || action.Args[0] != "src/main.rs" {
		t.Fatalf("unexpected action: %#v", action)
	}
	if state.TakeAction() != nil {
		t.Fatal("expected TakeAction to clear pending action")
	}
}

func TestUIEvalPowerAndMathHelpers(t *testing.T) {
	ev := uiEval{vars: map[string]any{"x": float64(2), "y": float64(3)}, work: 256, space: 4096}
	cases := []struct {
		expr any
		want float64
	}{
		{map[string]any{"op": "**", "args": []any{map[string]any{"ref": "x"}, map[string]any{"ref": "y"}}}, 8},
		{map[string]any{"op": "abs", "args": []any{float64(-4.5)}}, 4.5},
		{map[string]any{"op": "round", "args": []any{float64(2.5)}}, 3},
		{map[string]any{"op": "floor", "args": []any{float64(2.9)}}, 2},
		{map[string]any{"op": "ceil", "args": []any{float64(2.1)}}, 3},
		{map[string]any{"op": "trunc", "args": []any{float64(-2.9)}}, -2},
		{map[string]any{"op": "sqrt", "args": []any{float64(9)}}, 3},
	}
	for _, tc := range cases {
		got, ok := ev.resolve(tc.expr)
		if !ok || got != tc.want {
			t.Fatalf("resolve(%v) = (%v, %v), want (%v, true)", tc.expr, got, ok, tc.want)
		}
	}
}
