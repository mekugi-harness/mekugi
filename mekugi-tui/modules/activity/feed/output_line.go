package feed

// Source: internal/ui/activity/output_line.go@[11705e68]
import (
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

// LineText normalizes a bounded line for both retained content and display tails.
func LineText(raw []byte, limit int) string {
	line := string(raw)
	if len(line) > limit {
		line = strings.ToValidUTF8(line[:limit], "") + "…"
	}
	return strings.TrimRight(textsanitize.Safe(line, false), " ")
}
