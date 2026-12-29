package terminalui_test

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestLiveActivityMarkdownQuotes(t *testing.T) {
	p := terminalui.Painter{}
	for _, tc := range []struct {
		name, text string
		want       []string
	}{
		{"paragraph", "> **Quoted** text\n> second line\nafter", []string{"▎ Quoted text", "▎ second line", "after"}},
		{"nested", "> outer\n> > inner", []string{"▎ outer", "▎ ▎ inner"}},
		{"blank", "> one\n>\n> two", []string{"▎ one", "▎ ", "▎ two"}},
		{"empty", ">", []string{"▎ "}},
		{"list", "> - first\n> - second", []string{"▎ • first", "▎ • second"}},
		{"quoted code", "> ```text\n> > literal\n> ```", []string{"▎  > literal" + strings.Repeat(" ", 28)}},
		{"code unchanged", "```text\n> literal\n```", []string{" > literal" + strings.Repeat(" ", 30)}},
		{"inline unchanged", "value > threshold", []string{"value > threshold"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got := strings.Join(plainLines(p.Markdown(tc.text, 40, false)), "\n")
			if got != strings.Join(tc.want, "\n") {
				t.Fatalf("quote rendering: %q, want %q", got, strings.Join(tc.want, "\n"))
			}
		})
	}
	for _, width := range []int{1, 2, 12, 30} {
		rows := p.Markdown("> **Quoted words** that must wrap across multiple lines.", width, false)
		if len(rows) < 2 {
			t.Fatalf("quote did not wrap at width %d: %q", width, rows)
		}
		for _, row := range rows {
			if ansi.StringWidth(row) > width || !strings.HasPrefix(ansi.Strip(row), "▎") {
				t.Fatalf("quote rail or width lost at %d: %q", width, row)
			}
		}
	}
}

func TestUISnapshotMarkdownCodeFill(t *testing.T) {
	for _, tc := range []struct {
		name    string
		painter terminalui.Painter
	}{
		{"terminal", terminalui.Painter{}}, // Undetected theme, as behind mosh.
		{"dark", terminalui.Painter{Theme: diffrender.DarkTheme}},
		{"light", terminalui.Painter{Theme: diffrender.LightTheme}},
		{"reported_background", terminalui.Painter{Theme: diffrender.DarkTheme, Colors: terminalui.Colors{Background: diffrender.RGB{R: 40, G: 44, B: 52}, HasBackground: true}}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := tc.painter
			rows := p.Markdown("```diff\n+added\n\n-removed that must wrap\n```", 12, false)
			rows = append(rows, p.Markdown("```\nx\n```", 8, false)...)
			rows = append(rows, p.Markdown("```go\nfmt.Println(x)\n```", 30, false)...)
			rows = append(rows, p.Markdown("> **bold**", 30, false)...)
			rows = append(rows, "plain after code")
			uisnapshot.AssertTerminal(t, "testdata/snapshots/markdown_code_fill_"+tc.name+".txt", rows, 30)
		})
	}
}

func TestLiveActivityMarkdownTrimsOuterBlankLines(t *testing.T) {
	p := terminalui.Painter{}
	got := plainLines(p.Markdown("\n\n\nFirst paragraph.\n\nSecond paragraph.\n\n", 40, false))
	want := []string{"First paragraph.", "", "Second paragraph."}
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Fatalf("outer blank lines kept: %q, want %q", got, want)
	}
	if rows := p.Markdown("\n\n", 40, false); len(rows) != 0 {
		t.Fatalf("blank message rows: %q", rows)
	}
}

func TestMarkdownMermaid(t *testing.T) {
	p := terminalui.Painter{}
	source := "flowchart TD; A[Input] & B -- send --> C[Output]"
	text := "```mermaid\n" + source + "\n```"
	wide := strings.Join(plainLines(p.Markdown(text, 80, false)), "\n")
	if strings.Contains(wide, "flowchart") || !strings.Contains(wide, "Output") || !strings.Contains(wide, "◄") {
		t.Fatalf("diagram not rendered: %s", wide)
	}
	for _, tc := range []struct {
		text  string
		width int
	}{{text, 8}, {"```mermaid\n" + source, 80}, {"```mermaid\nflowchart TD; A -->\n```", 80}, {"```text\n" + source + "\n```", 80}} {
		got := strings.Join(plainLines(p.Markdown(tc.text, tc.width, false)), "\n")
		want := strings.Join(plainLines(p.Markdown(strings.Replace(tc.text, "```mermaid", "```text", 1), tc.width, false)), "\n")
		if got != want {
			t.Fatalf("source fallback lost: %q", got)
		}
	}
	quoted := strings.Join(plainLines(p.Markdown("> ```mermaid\n> graph;A-->B\n> ```", 80, false)), "\n")
	if !strings.Contains(quoted, "▎ ┌") || !strings.Contains(quoted, "◄") {
		t.Fatalf("quote diagram: %s", quoted)
	}
}

func TestInlinePreservesUnmatchedBoldDelimiters(t *testing.T) {
	p := terminalui.Painter{}
	if got := ansi.Strip(p.InlineComplete("Include **/*.go")); got != "Include **/*.go" {
		t.Fatalf("unmatched glob corrupted: %q", got)
	}
	if got := ansi.Strip(p.InlineComplete("**bold** and **/*.go")); got != "bold and **/*.go" {
		t.Fatalf("mixed bold and glob corrupted: %q", got)
	}
	if got := p.InlineComplete("Use **`code`** here"); !strings.Contains(got, "\x1b[1m") || strings.Contains(ansi.Strip(got), "**") {
		t.Fatalf("bold code span not rendered: %q", got)
	}
	if got := p.InlineComplete("See **/tmp/report** now"); !strings.Contains(got, "\x1b[1m") || ansi.Strip(got) != "See /tmp/report now" {
		t.Fatalf("bold absolute path not rendered: %q", got)
	}
	if got := p.InlineComplete("Scan **/*.go for **TODOs**"); !strings.Contains(got, "\x1b[1mTODOs") || ansi.Strip(got) != "Scan **/*.go for TODOs" {
		t.Fatalf("glob before bold corrupted: %q", got)
	}
	block := strings.Join(plainLines(p.MarkdownComplete("Match **/*.go or **/*.ts\n> Quote src/**/*.go or pkg/**/*.ts", 80, false)), "\n")
	if !strings.Contains(block, "Match **/*.go or **/*.ts") || !strings.Contains(block, "Quote src/**/*.go or pkg/**/*.ts") {
		t.Fatalf("MarkdownComplete corrupted globs: %q", block)
	}
}

func plainLines(lines []string) []string {
	plain := make([]string, len(lines))
	for i, line := range lines {
		plain[i] = ansi.Strip(line)
	}
	return plain
}

func TestAnswerMath(t *testing.T) {
	for _, tc := range []struct {
		source, want string
		live         bool
	}{
		{`Area $A = \pi r^2$ and $x_{12}^{-3}$.`, `Area A = π r² and x₁₂⁻³.`, false},
		{`$$F = m \times a$$`, `F = m × a`, false},
		{"$$\nx_1 \\leq x_2\n$$", "x₁ ≤ x₂", false},
		{`Keep $\frac{x^2+1}{y}$`, `Keep \frac{x^2+1}{y}`, false},
		{`Prices $10 and $20`, `Prices $10 and $20`, true},
		{`Pending $\frac{x^2+1}{`, `Pending …`, true},
		{"Pending\n$$\n\\frac{x^2+1}{", "Pending\n…", true},
		{`Pending $\frac{x^2+1}{`, `Pending $\frac{x^2+1}{`, false},
		{"`" + `$\pi r^2$` + "`", `$\pi r^2$`, false},
	} {
		p := terminalui.Painter{StreamingAnswer: tc.live}
		got := ansi.Strip(strings.Join(p.MarkdownAnswer(tc.source, 80, nil), "\n"))
		if got != tc.want {
			t.Errorf("source %q: got %q, want %q", tc.source, got, tc.want)
		}
	}
	p := terminalui.Painter{}
	if got := ansi.Strip(strings.Join(p.Markdown(`$x^2$`, 32, false), "\n")); got != "$x^2$" {
		t.Fatalf("ordinary input changed: %s", got)
	}
	source := "```latex\n" + `$\pi r^2$` + "\n```"
	if got := ansi.Strip(strings.Join(p.MarkdownAnswer(source, 32, nil), "\n")); !strings.Contains(got, `$\pi r^2$`) {
		t.Fatalf("fenced example changed: %s", got)
	}
}
