// Source: apps/mekugi/internal/router/{app_server_composer,app_server_shell}.go@[ce8700a8] draft painting and navigation layout.
package terminalsession

import (
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

// Layout and navigation share the same atomic-span layout as submitted input.
func draftLayout(theme diffrender.Theme, d composer.Draft, width int, shell bool) ([]string, []activityui.TextPoint) {
	if width == 0 {
		width = 80
	}
	// The shell marker occupies the prompt gutter, not a command cell.
	// Preserve byte offsets into the original draft for editing and submission.
	text, spans := d.Text, sessionpresentation.DraftSpans(d)
	if shell {
		text = text[1:]
		for i := range spans {
			spans[i].Start--
			spans[i].End--
		}
	}
	rows, points := activityui.LayoutSpans(theme, text, spans, width)
	if shell {
		for i := range points {
			points[i].Offset++
		}
	}
	last := points[len(points)-1]
	if width > 1 && last.Column >= width {
		rows = append(rows, "")
		points[len(points)-1] = activityui.TextPoint{Offset: len(d.Text), Row: len(rows) - 1}
	}
	if width > 1 {
		rows[len(rows)-1] += " "
	}
	return rows, points
}

// Paint complete logical lines before cutting them to the existing draft layout.
// Soft wraps must not change Bash's multiline lexical state or cursor geometry.
func PaintShellDraft(rows []string, text string, painter *terminalui.Painter) {
	lines := painter.Highlight("bash", textsanitize.Safe(text[1:], false)+"\n")
	line, column := 0, 0
	for i, row := range rows {
		if line >= len(lines) {
			break // The layout can add an empty row for the trailing caret.
		}
		width := ansi.StringWidth(row)
		painted := ansi.Cut(lines[line], column, column+width)
		rows[i] = painted + "\x1b[39m" + strings.Repeat(" ", max(0, width-ansi.StringWidth(painted)))
		column += width
		if column >= ansi.StringWidth(lines[line]) {
			line++
			column = 0
		}
	}
}
