package terminalview

import (
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// A nil body delegates original shapes to the existing renderer.
func (p *Painter) familyRows(f *presentation.Figure, width int) []string {
	switch f.Kind {
	case "cards":
		return p.cardsRows(f, width)
	case "diagram":
		return diagramRows(f, width)
	case "bar", "trend", "metrics", "ratings":
		return measurementsRows(f, width)
	case "pr":
		return p.prRows(f, width)
	case "report":
		return p.reportRows(f, width)
	case "table", "status":
		return p.statusRows(f, width)
	case "steps":
		return p.stepsRows(f, width)
	case "timeline":
		return timelineRows(f, width)
	}
	return nil
}

func (p *Painter) finishFigure(lines []string, f *presentation.Figure, width int) []string {
	write := func(text string) { lines = append(lines, strings.Split(ansi.Wrap(text, width, ""), "\n")...) }
	if f.Note != "" {
		write(f.Note)
	}
	if len(f.Sources) > 0 {
		write("Sources")
	}
	for i, source := range f.Sources {
		write(source.Label)
		rows := strings.Split(ansi.Hardwrap(source.URL, width, true), "\n")
		lines = append(lines, p.CopyWrapped(rows, terminalui.CopyFragment{
			ID:   terminalui.CopyID(source.URL, p.CopyScope+uint64(i)+1),
			Text: source.URL,
		}, 0)...)
	}
	return lines
}
