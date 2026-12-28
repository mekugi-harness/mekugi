package figureview

import "github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

// Answer renders assistant Markdown containing frozen views. Secondary
// surfaces such as reply excerpts and the /btw dock pass nil for static
// rendering. Unlike figure transport, a view fence cannot name a legacy item.
func Answer(p *terminalui.Painter, text string, width int, interactive func(*Figure, int) []string) []string {
	// Match the native reply budget even on imported or replayed transcripts.
	remaining := 8
	return p.MarkdownAnswer(text, width, func(body string, row int) []string {
		remaining--
		if remaining < 0 || len(body) > 65536 {
			return terminalui.Wrap(terminalui.Dim+"View unavailable"+terminalui.Reset, max(1, width), false)
		}
		// UIState validates the type and version on first render. Don't
		// decode an unchanged block again on each subsequent text delta.
		f := &Figure{Kind: "ui", Frozen: body}
		if interactive != nil {
			return interactive(f, row)
		}
		return Render(p, f, width)
	})
}
