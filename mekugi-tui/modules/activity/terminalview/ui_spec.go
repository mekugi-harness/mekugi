package terminalview

import (
	"cmp"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
)

const (
	inlineVisitLimit = 256
	inlineDepthLimit = 32
)

// Keep a traversal budget, not a global seen set: a child may appear in
// several places. Budgets limit rendering, never retained edit evidence.
type inlineWalker struct {
	spec              *presentation.UISpec
	theme             diffrender.Theme
	expanded          bool
	path              map[string]bool
	visits, remaining int
}

func (p *Painter) inlineUI(spec *presentation.UISpec, width int, expanded bool) []string {
	w := inlineWalker{spec: spec, theme: p.Theme, expanded: expanded, path: make(map[string]bool),
		remaining: inlineVisitLimit * feed.SummaryLineBytes}
	root := spec.Elements[spec.Root]
	if spec.Version == 1 && spec.Root != "" {
		rows := w.walk(spec.Root, width-2)
		if w.visits <= inlineVisitLimit && w.remaining >= 0 && len(rows) > 0 {
			return liveActivityIndent(rows, "  ")
		}
	}
	return w.fallback(root, width)
}

func (w *inlineWalker) fallback(e presentation.UIElement, width int) []string {
	title := cmp.Or(w.spec.FallbackText, e.Props.Title, e.Type, "Unsupported content")
	text := textsanitize.Safe(title[:min(len(title), feed.SummaryLineBytes)], false)
	text = strings.ReplaceAll(text, "\n", " ")
	return []string{truncateCompactLine(w.theme.Info()+"[WebUI]"+terminalui.Reset+" "+text, width)}
}

func (w *inlineWalker) tone(tone string) string {
	switch tone {
	case "done", "success":
		return w.theme.Success()
	case "warn":
		return w.theme.Warning()
	case "blocked", "error":
		return w.theme.Danger()
	case "active", "info":
		return w.theme.Info()
	default:
		return w.theme.Accent()
	}
}

func (w *inlineWalker) text(value string) string {
	w.remaining -= len(value) + 1
	if w.remaining < 0 {
		return ""
	}
	return textsanitize.Safe(value, false)
}

func (w *inlineWalker) walk(id string, width int) []string {
	w.visits++
	e := w.spec.Elements[id]
	if w.visits > inlineVisitLimit || w.remaining < 0 || w.path[id] || len(w.path) >= inlineDepthLimit {
		return w.fallback(e, width)
	}
	w.path[id] = true
	defer delete(w.path, id)
	p := e.Props
	const reset = terminalui.Reset
	var rows []string
	indent := ""
	switch e.Type {
	case "Card":
		title := "\x1b[1m" + w.tone(cmp.Or(p.Tone, p.Status)) + w.text(p.Title) + reset
		if p.Status != "" {
			title += " " + w.tone(p.Status) + w.text(p.Status) + reset
		}
		if p.Badge != "" {
			title += " [" + w.text(p.Badge) + "]"
		}
		rows = terminalui.Wrap(title, width, false)
		if p.Subtitle != "" {
			rows = append(rows, terminalui.Wrap(terminalui.Dim+w.text(p.Subtitle)+reset, width, false)...)
		}
		indent = terminalui.Dim + "│ " + reset
	case "Stack", "Checklist":
	case "Collapsible":
		if !p.DefaultOpen && !w.expanded {
			return terminalui.Hang("▸ ", w.text(p.Label), width)
		}
		rows = terminalui.Hang("▾ ", w.text(p.Label), width)
		indent = "  "
	case "CheckItem":
		var glyph string
		switch p.Status {
		case "done":
			glyph = "✓"
		case "active":
			glyph = "◉"
		case "pending":
			glyph = "○"
		case "blocked":
			glyph = "!"
		default:
			return w.fallback(e, width)
		}
		lead := w.tone(p.Status) + glyph + reset + " "
		if p.Index != nil {
			lead += strconv.Itoa(*p.Index) + ". "
		}
		rows = terminalui.Hang(lead, w.text(p.Label), width)
		if p.Detail != "" {
			rows = append(rows, terminalui.Hang("  ", terminalui.Dim+w.text(p.Detail)+reset, width)...)
		}
		indent = "  "
	case "Text":
		body := w.text(p.Body)
		if p.Muted {
			body = terminalui.Dim + body + reset
		}
		rows = terminalui.Wrap(body, width, p.Mono)
	case "Badge":
		rows = terminalui.Wrap(w.tone(p.Tone)+"["+w.text(p.Label)+"]"+reset, width, false)
	case "Callout":
		title := w.tone(p.Tone) + "[" + w.text(p.Tone) + "]" + reset
		if p.Title != "" {
			title += " " + w.text(p.Title)
		}
		rows = terminalui.Wrap(title, width, false)
		rows = append(rows, terminalui.Hang("  ", w.text(p.Body), width)...)
	case "KeyValue", "Table":
		rows = w.grid(e, width)
	case "BarChart":
		// Authored chart summaries contain the values, not just a title.
		// Keep the native writer's 1 KiB bound without clipping columns.
		summary := cmp.Or(w.spec.FallbackText, p.Title, e.Type)
		return terminalui.Hang(w.theme.Info()+"[WebUI]"+reset+" ", w.text(summary[:min(len(summary), 1024)]), width)
	case "FlowDiagram", "LineChart":
		kind := "Flow diagram"
		if e.Type == "LineChart" {
			kind = "Line chart"
		}
		title := kind
		if p.Title != "" {
			title += ": " + w.text(p.Title[:min(len(p.Title), 80)])
		}
		rows = terminalui.Hang(w.theme.Info()+"[WebUI]"+reset+" ", title, width)
		rows = append(rows, terminalui.Wrap("This visual is not available in the terminal. Open this thread in WebUI.", width, false)...)
		if summary := w.spec.FallbackText; summary != "" {
			rows = append(rows, terminalui.Wrap(w.text(summary[:min(len(summary), 1024)]), width, false)...)
		}
		return rows
	default:
		return w.fallback(e, width)
	}
	if width < 8 {
		indent = ""
	}
	gap := 1
	if e.Type == "Stack" && p.Gap != nil {
		gap = min(4, max(0, *p.Gap))
	}
	previousSingle := false
	for _, child := range e.Children {
		if w.visits > inlineVisitLimit || w.remaining < 0 {
			break
		}
		next := w.walk(child, width-ansi.StringWidth(indent))
		if len(next) == 0 {
			continue
		}
		if e.Type == "Stack" && len(rows) > 0 {
			if p.Direction == "horizontal" {
				last := len(rows) - 1
				if previousSingle && len(next) == 1 && ansi.StringWidth(rows[last])+gap+ansi.StringWidth(next[0]) <= width {
					rows[last] += strings.Repeat(" ", gap) + next[0]
					continue
				}
			} else {
				for i := 1; i < gap; i++ {
					rows = append(rows, "")
				}
			}
		}
		previousSingle = len(next) == 1
		rows = append(rows, liveActivityIndent(next, indent)...)
	}
	return rows
}

// Keep columns aligned if they fit. On narrow terminals, label each value
// instead of truncating a cell or splitting a multi-column grapheme.
func (w *inlineWalker) grid(e presentation.UIElement, width int) []string {
	p := e.Props
	var rows []string
	// Wide tables repeat each header per record. Charge for every use, not
	// just the first, and wrap long keys rather than truncating a hanging lead.
	pair := func(key, value string) {
		lead := w.theme.Info() + strings.ReplaceAll(w.text(key), "\n", " ") + ": " + terminalui.Reset
		if ansi.StringWidth(lead) > width/2 {
			rows = append(rows, terminalui.Wrap(lead+value, width, false)...)
		} else {
			rows = append(rows, terminalui.Hang(lead, value, width)...)
		}
	}
	limit := min(len(p.Rows), inlineVisitLimit)
	if e.Type == "KeyValue" {
		for _, row := range p.Rows[:limit] {
			if row.Cells != nil {
				return w.fallback(e, width)
			}
			pair(row.Key, w.text(row.Value))
		}
	} else {
		if len(p.Columns) == 0 || len(p.Columns) > inlineVisitLimit {
			return w.fallback(e, width)
		}
		grid := make([][]string, limit+1)
		columns := make([]int, len(p.Columns))
		total := 3 * (len(columns) - 1)
		for i := range grid {
			cells := p.Columns
			if i > 0 {
				cells = p.Rows[i-1].Cells
			}
			if len(cells) != len(columns) {
				return w.fallback(e, width)
			}
			grid[i] = make([]string, len(columns))
			for j, cell := range cells {
				text := strings.ReplaceAll(w.text(cell), "\n", " ")
				grid[i][j] = text
				if size := ansi.StringWidth(text); size > columns[j] {
					total += size - columns[j]
					columns[j] = size
				}
			}
		}
		for i, cells := range grid {
			if total > width && limit > 0 {
				if i == 0 {
					continue
				}
				if i > 1 {
					rows = append(rows, "")
				}
				for j, cell := range cells {
					pair(grid[0][j], cell)
					if w.remaining < 0 {
						return nil
					}
				}
				continue
			}
			var line strings.Builder
			for j, cell := range cells {
				if j > 0 {
					line.WriteString(" │ ")
				}
				line.WriteString(cell)
				if j+1 < len(cells) {
					line.WriteString(strings.Repeat(" ", columns[j]-ansi.StringWidth(cell)))
				}
			}
			text := line.String()
			if i == 0 {
				text = w.theme.Info() + text + terminalui.Reset
			}
			rows = append(rows, terminalui.Wrap(text, width, false)...)
		}
	}
	if limit < len(p.Rows) {
		rows = append(rows, truncateCompactLine(Elision{Hidden: len(p.Rows) - limit}.String(), width))
	}
	return rows
}
