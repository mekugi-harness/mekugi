package terminalview

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
)

func TestPRWidths(t *testing.T) {
	var p Painter
	long := strings.Repeat("界👩‍💻", 28)
	f := prFigure(t, "draft", "approved", 2, []statusItem{{Label: "CI", State: "running"}, {Label: "Tests", State: "failed"}})
	f.Frozen = strings.NewReplacer("fix/deadline", long, "orbit/client\"", long+"/client\"", "1767225600", "0").Replace(f.Frozen)
	for _, width := range []int{96, 76, 56, 40, 24} {
		lines := p.figureRows(f, width)
		text := strings.Join(lines, "")
		if strings.Count(text, long) != 2 {
			t.Fatal("lost branch or repository text")
		}
		for _, want := range []string{long + "/client", "→ main", "-0", "Review: approved", "Unresolved threads: 2", "failed · 0/2 passed", "running", "1970-01-01", "https://github.com/orbit/client/pull/42"} {
			if !strings.Contains(text, want) {
				t.Fatalf("%d missing %q: %v", width, want, lines)
			}
		}
		for _, line := range lines {
			if ansi.StringWidth(line) > min(width, 76) || strings.Count(line, "👩") != strings.Count(line, "👩‍💻") {
				t.Fatalf("%d: %q", width, line)
			}
		}
	}
}

func TestPRChecks(t *testing.T) {
	var p Painter
	for want, checks := range map[string][]statusItem{"Checks unknown": nil, "No checks reported": {}, "1/1 passed": {{State: "passed", Label: "CI"}}} {
		f := prFigure(t, "open", "", 0, checks)
		text := strings.Join(p.figureRows(f, 76), "\n")
		if !strings.Contains(text, want) || strings.Contains(text, "Review:") {
			t.Fatal(text)
		}
		f.Frozen = strings.Replace(f.Frozen, "https:", "http:", 1)
		if !strings.Contains(strings.Join(p.figureRows(f, 76), ""), f.Fallback) {
			t.Fatal("accepted unsafe URL")
		}
	}
}
