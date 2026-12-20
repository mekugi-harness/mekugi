package figureview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/charmbracelet/x/ansi"
)

func TestPRWidths(t *testing.T) {
	p := painter{Painter: &terminalui.Painter{}}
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
	p := painter{Painter: &terminalui.Painter{}}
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

func prFigure(t *testing.T, state, review string, unresolved int, checks []statusItem) *Figure {
	t.Helper()
	const title = "Keep retries within the request deadline"
	data := map[string]any{"type": "pr", "version": 2, "title": title, "number": 42, "state": state, "repo": "orbit/client", "url": "https://github.com/orbit/client/pull/42", "head": "fix/deadline", "base": "main", "author": "sam", "commit": "ab12cde", "observedAt": 1767225600, "changes": map[string]int{"files": 2, "additions": 16, "deletions": 0, "commits": 1}, "unresolved": unresolved}
	if review != "" {
		data["review"] = review
	}
	if checks != nil {
		counts := map[string]int{"total": len(checks)}
		for s := range statusGlyphs {
			counts[s] = 0
		}
		for _, item := range checks {
			counts[item.State]++
		}
		data["checks"] = checks
		data["checkCounts"] = counts
	}
	raw, err := json.Marshal(&data)
	if err != nil {
		t.Fatal(err)
	}
	return &Figure{Heading: title, Kind: "pr", Frozen: string(raw), Fallback: "invalid PR snapshot"}
}
