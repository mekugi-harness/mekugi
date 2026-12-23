package terminalsession

import (
	"fmt"
	"math"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
)

func contextCategoryMarker(id, dim, reset string) string {
	switch id {
	case "userMessages":
		return "\x1b[38;5;75m◉" + reset // sky blue
	case "agentResponses":
		return "\x1b[38;5;78m◉" + reset // emerald
	case "toolActivity":
		return "\x1b[38;5;215m◉" + reset // amber/orange
	case "runtimeNotices":
		return "\x1b[38;5;203m◉" + reset // coral red
	case "systemInstructions":
		return "\x1b[38;5;110m⊜" + reset // slate blue
	case "systemTools":
		return "\x1b[38;5;146m⊜" + reset // muted indigo
	case "mcpTools":
		return "\x1b[38;5;141m⊜" + reset // violet
	case "skills":
		return "\x1b[38;5;114m⊜" + reset // sage green
	case "freeSpace":
		return dim + "□" + reset
	default:
		return dim + "□" + reset
	}
}

func formatCompactTokens(n int64) string {
	if n >= 1_000_000 {
		return fmt.Sprintf("%.1fM", float64(n)/1_000_000)
	}
	if n >= 1_000 {
		return fmt.Sprintf("%.1fk", float64(n)/1_000)
	}
	return fmt.Sprintf("%d", n)
}

func allocateGridCells(categories []sessionpresentation.ContextBreakdownCategory, totalWindow int64, totalCells int) []string {
	if totalCells <= 0 {
		return nil
	}
	denom := totalWindow
	if denom <= 0 {
		for _, c := range categories {
			if c.ID != "freeSpace" && c.Tokens > 0 {
				denom += c.Tokens
			}
		}
	}
	if denom <= 0 {
		out := make([]string, totalCells)
		for i := range out {
			out[i] = "freeSpace"
		}
		return out
	}

	counts := make([]int, len(categories))
	type remEntry struct {
		idx int
		rem float64
	}
	rems := make([]remEntry, len(categories))
	assigned := 0
	for i, c := range categories {
		if c.Tokens <= 0 {
			continue
		}
		exact := float64(c.Tokens) * float64(totalCells) / float64(denom)
		whole := int(math.Floor(exact))
		if whole == 0 && c.ID != "freeSpace" && c.Tokens > 0 {
			whole = 1
		}
		counts[i] = whole
		rems[i] = remEntry{idx: i, rem: exact - float64(whole)}
		assigned += whole
	}
	for assigned > totalCells {
		best := -1
		for i, n := range counts {
			if n > 1 && (best == -1 || n > counts[best]) {
				best = i
			}
		}
		if best == -1 {
			break
		}
		counts[best]--
		assigned--
	}
	for assigned < totalCells {
		best := -1
		for _, r := range rems {
			if categories[r.idx].Tokens <= 0 {
				continue
			}
			if best == -1 || r.rem > rems[best].rem {
				best = r.idx
			}
		}
		if best == -1 {
			break
		}
		counts[best]++
		rems[best].rem = -1
		assigned++
	}

	cells := make([]string, 0, totalCells)
	for i, c := range categories {
		for k := 0; k < counts[i] && len(cells) < totalCells; k++ {
			cells = append(cells, c.ID)
		}
	}
	for len(cells) < totalCells {
		cells = append(cells, "freeSpace")
	}
	return cells
}

func renderContextGridRows(view *sessionpresentation.ContextBreakdownView, cols, rows int, dim, reset string) []string {
	cells := allocateGridCells(view.Categories, view.ContextWindow, cols*rows)
	out := make([]string, 0, rows)
	for r := 0; r < rows; r++ {
		var b strings.Builder
		for c := 0; c < cols; c++ {
			b.WriteString(contextCategoryMarker(cells[r*cols+c], dim, reset))
			if c+1 < cols {
				b.WriteByte(' ')
			}
		}
		out = append(out, b.String())
	}
	return out
}

func renderContextLines(view *sessionpresentation.ContextBreakdownView, contentWidth int, accent, dim, bold, reset string) []string {
	var lines []string
	prefix := ""
	if view.Estimated {
		prefix = "~"
	}
	modelLabel := view.Model
	if modelLabel == "" {
		modelLabel = "Unknown model"
	}
	if view.ReasoningEffort != "" {
		modelLabel = fmt.Sprintf("%s (%s)", modelLabel, view.ReasoningEffort)
	}

	usageSummary := fmt.Sprintf("%s%s tokens", prefix, formatCompactTokens(view.UsedTokens))
	if view.ContextWindow > 0 {
		pct := float64(view.UsedTokens) * 100 / float64(view.ContextWindow)
		usageSummary = fmt.Sprintf("%s%s/%s tokens (%.1f%%)", prefix, formatCompactTokens(view.UsedTokens), formatCompactTokens(view.ContextWindow), pct)
	}
	headerLine := bold + accent + panelText(modelLabel) + reset + " · " + bold + usageSummary + reset

	var thresholds []string
	if view.AutoCompactLimit > 0 {
		thresholds = append(thresholds, fmt.Sprintf("Auto-compact at %s", formatCompactTokens(view.AutoCompactLimit)))
	}
	if view.UsageNoticePercent > 0 {
		thresholds = append(thresholds, fmt.Sprintf("Notice at %d%%", view.UsageNoticePercent))
	}
	if view.Estimated {
		thresholds = append(thresholds, "Estimated")
	}

	legend := make([]string, 0, len(view.Categories)+4)
	legend = append(legend, headerLine)
	if len(thresholds) > 0 {
		legend = append(legend, dim+strings.Join(thresholds, " · ")+reset)
	}
	legend = append(legend, bold+"Token usage by category"+reset)

	denom := view.ContextWindow
	if denom <= 0 {
		denom = view.UsedTokens
	}
	for _, cat := range view.Categories {
		marker := contextCategoryMarker(cat.ID, dim, reset)
		pctStr := ""
		if denom > 0 {
			pctStr = fmt.Sprintf(" (%.1f%%)", float64(cat.Tokens)*100/float64(denom))
		}
		legend = append(legend, fmt.Sprintf("%s %s: %s%s tokens%s%s", marker, panelText(cat.Label), bold, formatCompactTokens(cat.Tokens), reset, dim+pctStr+reset))
	}
	if view.AutoCompactLimit > 0 && view.ContextWindow > view.AutoCompactLimit {
		buf := view.ContextWindow - view.AutoCompactLimit
		legend = append(legend, fmt.Sprintf("\x1b[38;5;141m⊞%s Compact buffer: %s%s tokens%s %s(reserved headroom)%s", reset, bold, formatCompactTokens(buf), reset, dim, reset))
	}

	if contentWidth >= 78 {
		// Side-by-side: 20x10 on wide terminals (>=98), 15x10 on medium terminals (78..97)
		cols, rows := 15, 10
		if contentWidth >= 98 {
			cols, rows = 20, 10
		}
		gridWidth := cols*2 - 1
		gridRows := renderContextGridRows(view, cols, rows, dim, reset)
		rowCount := max(len(gridRows), len(legend))
		for i := 0; i < rowCount; i++ {
			left := strings.Repeat(" ", gridWidth)
			if i < len(gridRows) {
				left = gridRows[i]
			}
			right := ""
			if i < len(legend) {
				right = legend[i]
			}
			lines = append(lines, left+"   "+ansi.Truncate(right, max(1, contentWidth-gridWidth-3), "…"))
		}
	} else {
		// Compact / narrow layout: header, dynamic 10-20x6 grid, then category legend
		for _, l := range legend[:min(2, len(legend))] {
			lines = append(lines, ansi.Truncate(l, contentWidth, "…"))
		}
		lines = append(lines, "")
		cols := min(20, max(10, (contentWidth+1)/2))
		rows := 6
		lines = append(lines, renderContextGridRows(view, cols, rows, dim, reset)...)
		lines = append(lines, "")
		for _, l := range legend[min(2, len(legend)):] {
			lines = append(lines, ansi.Truncate(l, contentWidth, "…"))
		}
	}

	appendTreeSection := func(title, hint string, items []sessionpresentation.ContextBreakdownItem) {
		if len(items) == 0 {
			return
		}
		lines = append(lines, "")
		heading := bold + title + reset
		if hint != "" {
			heading += dim + " · " + hint + reset
		}
		lines = append(lines, heading)
		for _, item := range items {
			label := panelText(item.Name)
			if item.Path != "" {
				label = panelText(item.Path)
			}
			row := fmt.Sprintf(" %s└%s %s: %s%s tokens%s", dim, reset, label, bold, formatCompactTokens(item.Tokens), reset)
			lines = append(lines, ansi.Truncate(row, contentWidth, "…"))
		}
	}

	appendTreeSection("Skill files", "/skills", view.Skills)
	appendTreeSection("MCP servers", "", view.McpServers)
	appendTreeSection("Attached sources", "", view.Sources)

	lines = append(lines, "")
	lines = append(lines, dim+"Related: /skills · /compact · /rewind"+reset)
	return lines
}
