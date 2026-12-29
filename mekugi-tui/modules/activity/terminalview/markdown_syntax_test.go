package terminalview

import (
	"strconv"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"

	"github.com/charmbracelet/x/ansi"
	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
)

func TestIntelligentAnswerFenceBoundaries(t *testing.T) {
	const raw = `{"version":1,"type":"ui","nodes":[{"kind":"Value","props":{"value":"Frozen"}}]}`
	const view = "```mekugi-view\n" + raw + "\n```"
	for _, tc := range []struct{ name, agent, kind, body string }{
		{"backtick example", "Main", "text", "````markdown\n" + view + "\n````"},
		{"tilde example", "Main", "text", "~~~markdown\n" + view + "\n~~~"},
		{"user", "You", "user", view},
		{"quoted", "Main", "text", "> " + strings.ReplaceAll(view, "\n", "\n> ")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			v := NewView()
			v.Conversation = true
			v.Update(&presentation.Publication{Entries: []presentation.Entry{{Seq: 1, Agent: tc.agent, Kind: tc.kind, Text: tc.body}}}, Display{})
			if got := ansi.Strip(strings.Join(v.RenderConversation(120).Lines, "\n")); !strings.Contains(got, "nodes") {
				t.Fatalf("example was promoted to an answer view:\n%s", got)
			}
		})
	}
	p := Painter{}
	if summary := p.Summary([]Block{{Kind: "final", Body: view}}, 80); summary != "Answer view" {
		t.Fatalf("roster exposed the frozen payload: %q", summary)
	}
	v := NewView()
	v.Conversation = true
	body := "Before\n```mekugi-view\n{broken\n```\n" + strings.Replace(view, `"version":1`, `"version":99`, 1) + "\n" + view + "\nAfter"
	v.Update(&presentation.Publication{Entries: []presentation.Entry{{Seq: 1, Agent: "Main", Kind: "text", Text: body}}}, Display{})
	got := ansi.Strip(strings.Join(v.RenderConversation(120).Lines, "\n"))
	if strings.Count(got, "View unavailable") != 2 || !strings.Contains(got, "Before") || strings.Count(got, "Frozen") != 1 || !strings.Contains(got, "After") || strings.Contains(got, "nodes") {
		t.Fatalf("malformed view displaced neighboring content:\n%s", got)
	}
}

func TestMarkdownClosingFenceBoundaries(t *testing.T) {
	for _, tc := range []struct {
		close string
		valid bool
	}{{"````", true}, {"``` \t", true}, {"   ```", true}, {"``", false}, {"~~~", false}, {"```go", false}, {"    ```", false}, {"\t```", false}} {
		t.Run(strconv.Quote(tc.close), func(t *testing.T) {
			p := Painter{}
			body := "```text\ncode\n" + tc.close
			painted := ansi.Strip(strings.Join(p.Markdown(body+"\n**AFTER**", 24, false), "\n"))
			if strings.Contains(painted, "**AFTER**") == tc.valid {
				t.Fatalf("closing=%v: %q", tc.valid, painted)
			}
			paragraphs := activitymodel.Paragraphs("Run\n" + body + "\n\nRead `next.go`")
			if (len(paragraphs) == 2) != tc.valid {
				t.Fatalf("paragraphs=%q", paragraphs)
			}
			block := activitymodel.ParseOperation("Run\n" + body)
			if (block.Code == "code") != tc.valid {
				t.Fatalf("code=%q", block.Code)
			}
			sections := presentation.ReasoningSections(body + "\n# AFTER\n\nA paragraph.")
			if (len(sections) == 2 && sections[1].Label == "AFTER") != tc.valid {
				t.Fatalf("sections=%+v", sections)
			}
		})
	}
	p := Painter{}
	if got := ansi.Strip(p.Summary([]Block{{Kind: "answer", Body: "```mermaid\n   ```` \t\nAFTER"}}, 40)); strings.Contains(got, "```") || strings.Contains(got, "AFTER") {
		t.Fatalf("empty Mermaid summary includes closing fence or prose: %q", got)
	}
}
