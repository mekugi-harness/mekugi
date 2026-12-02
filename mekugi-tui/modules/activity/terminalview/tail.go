package terminalview

import (
	"regexp"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"

	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

// Bounded tails show the latest rows of something still growing and count
// what they leave out. Live thinking tails its painted rows; command output
// tails its lines as they stream, in memory bounded by the tail.
const (
	OutputTailLines = activitymodel.SummaryLines
	OutputTailBytes = activitymodel.SummaryLineBytes // Per line, before sanitizing.
	// A burst rolls through at most this many of its latest lines.
	OutputPendingLines = 64
)

// BlankRow reports a painted row without text: a paragraph gap or an empty
// quote row.
func BlankRow(row string) bool {
	return strings.Trim(ansi.Strip(row), " │▎") == ""
}

// TailRows keeps the last limit rows with text and counts the text rows
// before them. Paragraph gaps take no place, so the tail always shows text.
func TailRows(rows []string, limit int) ([]string, int) {
	var tail []string
	hidden := 0
	for _, row := range slices.Backward(rows) {
		switch {
		case BlankRow(row):
		case len(tail) < limit:
			tail = append(tail, row)
		default:
			hidden++
		}
	}
	slices.Reverse(tail)
	return tail, hidden
}

// Underline marks a row's toggle under the pointer.
func Underline(text string) string {
	var out strings.Builder
	out.WriteString("\x1b[4m")
	var state byte
	for len(text) > 0 {
		seq, _, n, next := ansi.DecodeSequence(text, state, nil)
		out.WriteString(seq)
		// Nested colors and syntax highlighting can reset all attributes or
		// explicitly end an underline. Keep the hover decoration throughout.
		if strings.HasPrefix(seq, "\x1b[") && strings.HasSuffix(seq, "m") {
			out.WriteString("\x1b[4m")
		}
		text, state = text[n:], next
	}
	out.WriteString("\x1b[24m")
	return out.String()
}

// Match the statBar producer's styled span, not bar-like filename text.
var editStatBarPattern = regexp.MustCompile(`\x1b\[[0-9;]*m━*\x1b\[[0-9;]*m━*` + regexp.QuoteMeta("\x1b[39m"+terminalui.Dim) + "━*" + regexp.QuoteMeta(terminalui.Undim))
var editGutterPattern = regexp.MustCompile(`^ *(?:[│└├]─? )? *`)

// UnderlineEdit marks text, not the tree gutter, alignment gaps, or stat bar.
func UnderlineEdit(text string) string {
	var out strings.Builder
	var state byte
	plain := ansi.Strip(text)
	gutter := ansi.StringWidth(editGutterPattern.FindString(plain))
	bar := -1
	if span := editStatBarPattern.FindStringIndex(text); span != nil {
		bar = ansi.StringWidth(text[:span[0]])
	}
	column := 0
	underlined := false
	for len(text) > 0 {
		seq, width, n, next := ansi.DecodeSequence(text, state, nil)
		if width > 0 {
			r, _ := utf8.DecodeRuneInString(seq)
			mark := !unicode.IsSpace(r) && column >= gutter && !(bar >= 0 && column >= bar && column < bar+statBarCells)
			if mark != underlined {
				if mark {
					out.WriteString("\x1b[4m")
				} else {
					out.WriteString("\x1b[24m")
				}
				underlined = mark
			}
			column += width
		}
		out.WriteString(seq)
		if strings.HasPrefix(seq, "\x1b[") && strings.HasSuffix(seq, "m") {
			out.WriteString("\x1b[24m")
			underlined = false
		}
		text, state = text[n:], next
	}
	out.WriteString("\x1b[24m")
	return out.String()
}

// outputText sanitizes one bounded line; blank lines carry nothing.
func outputText(raw []byte) string {
	line := activitymodel.LineText(raw, OutputTailBytes)
	if strings.TrimSpace(line) != "" {
		return line
	}
	return ""
}
