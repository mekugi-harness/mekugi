package terminalview

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestTimeline(t *testing.T) {
	var p Painter
	for _, w := range []int{100, 76, 56, 40, 24} {
		for _, raw := range []string{buildSchedule, decisionSchedule, strings.Replace(decisionSchedule, "Release", strings.Repeat("開👩‍💻", 12), 1)} {
			rows := p.figureRows(&presentation.Figure{Kind: "timeline", Frozen: raw}, w)
			for _, line := range rows {
				if ansi.StringWidth(line) > min(w, 76) {
					t.Fatalf("%d: %q", w, line)
				}
			}
			out := strings.Join(rows, " ")
			if raw == buildSchedule {
				if !strings.Contains(out, "2024-01-01") || !strings.Contains(out, "UTC") || !strings.Contains(out, "30 s") {
					t.Fatal(out)
				}
			} else if !strings.Contains(out, "blocked") || !strings.Contains(out, "Approved") || (raw == decisionSchedule && (w >= 40) != strings.Contains(out, "┄")) {
				t.Fatal(out)
			}
		}
	}
	for _, bad := range []string{"{}", strings.Replace(decisionSchedule, "start\":5", "start\":3", 1), strings.Replace(buildSchedule, "1704067210", "1704067210.5", 1), strings.Replace(decisionSchedule, "at\":15", "at\":21", 1)} {
		if rows := timelineRows(&presentation.Figure{Frozen: bad}, 24); rows[0] != "Invalid timeline data" {
			t.Fatal(rows)
		}
	}
}

func TestTimelineDenseDegradation(t *testing.T) {
	raw := strings.Replace(decisionSchedule, `"end":5`, `"end":0.01`, 1)
	rows := timelineRows(&presentation.Figure{Frozen: raw}, 76)
	out := strings.Join(rows, "\n")
	if strings.Contains(out, "█") || !strings.Contains(out, "0 min → 0.01 min (0.01 min)") || !strings.Contains(out, "Approved") {
		t.Fatal(out)
	}
}
