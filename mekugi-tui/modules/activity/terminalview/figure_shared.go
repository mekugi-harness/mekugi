package terminalview

import (
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// A nil body delegates original shapes to the existing renderer.
func familyRows(f *presentation.Figure, width int) []string {
	switch f.Kind {
	case "cards":
		return cardsRows(f, width)
	case "diagram":
		return diagramRows(f, width)
	case "bar", "trend", "metrics", "ratings":
		return measurementsRows(f, width)
	case "pr":
		return prRows(f, width)
	case "report":
		return reportRows(f, width)
	case "table", "status":
		return statusRows(f, width)
	case "steps":
		return stepsRows(f, width)
	case "timeline":
		return timelineRows(f, width)
	}
	return nil
}

func finishFigure(lines []string, f *presentation.Figure, width int) []string {
	write := func(text string) { lines = append(lines, strings.Split(ansi.Wrap(text, width, ""), "\n")...) }
	if f.Note != "" {
		write(f.Note)
	}
	if len(f.Sources) > 0 {
		write("Sources")
	}
	for _, source := range f.Sources {
		write(source.Label)
		lines = append(lines, strings.Split(ansi.Hardwrap(source.URL, width, true), "\n")...)
	}
	return lines
}
