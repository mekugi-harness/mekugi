package figureview

import (
	"cmp"
	"maps"
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/pmezard/go-difflib/difflib"
)

type uiLayout struct {
	painter
	focus     int
	positions []int
}

func (l *uiLayout) heading(text string, width int) []string {
	return terminalui.Wrap(l.Theme.HeadingColor(3)+"\x1b[1m"+text+terminalui.Reset, width, false)
}

// Stack narrow cells rather than clip values. Track the first painted row
// of every control even when adjacent columns have different heights.
func (l *uiLayout) group(nodes []uiNode, width, columns, start int) []string {
	cols := max(1, min(columns, len(nodes), (width+2)/22))
	cell := (width+2)/cols - 2
	var rows []string
	for group := range slices.Chunk(nodes, cols) {
		top := len(rows)
		for col := range group {
			for i, line := range l.node(&group[col], cell, start+top) {
				if top+i == len(rows) {
					rows = append(rows, "")
				}
				pad := max(0, col*(cell+2)-ansi.StringWidth(rows[top+i]))
				rows[top+i] += strings.Repeat(" ", pad) + line
			}
		}
	}
	return rows
}

func (n *uiNode) label(key string) string {
	return figureText(uiString(n.Props[key]))
}

func (n *uiNode) unit() string {
	unit := n.label("unit")
	if unit == "" || unit == "%" {
		return unit
	}
	return " " + unit
}

func (n *uiNode) text() string {
	if n.Kind == "Value" {
		return textsanitize.Safe(uiString(n.Props["value"]), false)
	}
	var b strings.Builder
	for i := range n.Children {
		b.WriteString(n.Children[i].text())
	}
	return b.String()
}

func (l *uiLayout) node(n *uiNode, width, start int) []string {
	if n.Kind == "Display" {
		return l.figureRows(n.display, width)
	}
	var rows []string
	if title := n.label("title"); title != "" {
		rows = l.heading(title, width)
	}
	start += len(rows)
	line := func(text string) []string {
		return append(rows, terminalui.Wrap(text, width, false)...)
	}
	switch n.Kind {
	case "Stack", "Row", "Grid", "Card", "Cards":
		if n.Kind == "Cards" && len(n.Children) == 0 {
			return line("No matching rows")
		}
		cols := 1
		if n.Kind == "Row" {
			cols = len(n.Children)
		} else if n.Kind == "Grid" || n.Kind == "Cards" {
			cols = 2
			if count, ok := n.Props["columns"].(float64); ok {
				cols = int(count)
			}
		}
		return append(rows, l.group(n.Children, width, cols, start)...)
	case "Empty":
		return line("No matching rows")
	case "Divider":
		return line(terminalui.Dim + strings.Repeat("─", width) + terminalui.Reset)
	case "Pending":
		return line(terminalui.Dim + "… " + n.label("for") + terminalui.Reset)
	case "Math":
		tex := terminalui.MathText(n.label("tex"))
		display, ok := n.Props["display"].(bool)
		if tex == "" || !ok && n.Props["display"] != nil {
			return line("Formula unavailable")
		}
		if display && ansi.StringWidth(tex)+2 <= width {
			tex = "  " + tex
		}
		return line(l.Theme.Accent() + tex + terminalui.Reset)
	case "Text", "Value":
		return line(n.text())
	case "Heading":
		return append(rows, l.heading(n.text(), width)...)
	case "Badge":
		return line(l.Theme.Accent() + "[" + n.text() + "]" + terminalui.Reset)
	case "Markdown":
		return append(rows, l.MarkdownAnswer(n.text(), width, nil)...)
	case "Code", "Diff":
		lang, body := "", n.text()
		if n.Kind == "Code" {
			if resolved, ok := n.Props["text"].(string); ok {
				body = textsanitize.Safe(resolved, false)
			}
		} else {
			lang = "diff"
			if resolved, ok := n.Props["diff"].(string); ok {
				if strings.Count(resolved, "\n") > 2048 {
					return line("Diff unavailable")
				}
				body = strings.TrimSuffix(textsanitize.Safe(resolved, false), "\n")
				if body == "" {
					return line("No changes")
				}
			} else if changeID, ok := n.Props["changeId"].(string); ok && strings.TrimSpace(changeID) != "" {
				return line("Diff: " + figureText(changeID))
			} else {
				before := textsanitize.Safe(uiString(n.Props["before"]), false)
				after := textsanitize.Safe(uiString(n.Props["after"]), false)
				if strings.Count(before, "\n")+strings.Count(after, "\n") > 2048 {
					return line("Diff unavailable")
				}
				diff, err := difflib.GetUnifiedDiffString(difflib.UnifiedDiff{
					A: difflib.SplitLines(before), B: difflib.SplitLines(after),
					FromFile: "before", ToFile: "after", Context: 3,
				})
				if err != nil {
					return line("Diff unavailable")
				}
				if diff == "" {
					return line("No changes")
				}
				body = strings.TrimSuffix(diff, "\n")
			}
		}
		for _, part := range l.Highlight(lang, body) {
			rows = append(rows, terminalui.Wrap(part, width, true)...)
		}
		return rows
	case "Checklist":
		done := 0
		for i := range n.Children {
			if checked, _ := n.Children[i].Props["checked"].(bool); checked {
				done++
			}
		}
		summary := terminalui.Dim + strconv.Itoa(done) + "/" + strconv.Itoa(len(n.Children)) + " done" + terminalui.Reset
		rows = append(rows, terminalui.Wrap(summary, width, false)...)
		return append(rows, l.group(n.Children, width, 1, start+len(rows))...)
	case "Sources":
		rawItems, _ := n.Props["items"].([]any)
		var parts []string
		for _, raw := range rawItems {
			rec, _ := raw.(map[string]any)
			label := figureText(uiString(rec["label"]))
			if url, ok := rec["url"].(string); ok && url != "" {
				parts = append(parts, label+" ("+figureText(url)+")")
			} else if path, ok := rec["path"].(string); ok && path != "" {
				ref := figureText(path)
				if num, ok := rec["line"].(float64); ok && num >= 1 {
					ref += ":" + strconv.Itoa(int(num))
				}
				parts = append(parts, label+" ("+ref+")")
			}
		}
		if len(parts) == 0 {
			return rows
		}
		return line("Sources: " + strings.Join(parts, " · "))
	case "Image":
		return line("Image: " + n.label("alt"))
	case "Metric":
		return line(n.label("label") + "  " + l.Theme.Accent() + "\x1b[1m" + n.label("value") + n.unit() + terminalui.Reset)
	case "BarChart", "LineChart", "Table":
		f := n.display
		if len(f.Bars) > 0 {
			return append(rows, figureBars(f.Bars, width)...)
		}
		if len(f.Columns) == 0 {
			return line("No matching rows")
		}
		if len(f.Lines) > 0 {
			rows = append(rows, terminalui.Wrap(l.Theme.Accent()+f.Lines[0]+terminalui.Reset, width, true)...)
		}
		return l.appendFigureTable(rows, f, width)
	case "Link":
		return line(n.label("label") + " " + n.label("url"))
	default:
		controls := l.control(n, width, start)
		rows = append(rows, controls...)
		if n.Kind == "Details" {
			rows = append(rows, l.group(n.Children, width, 1, start+len(controls))...)
		}
		return rows
	}
}

func (l *uiLayout) control(n *uiNode, width, start int) []string {
	active := n.control >= 0 && l.focus == n.control
	if n.control >= 0 {
		l.positions[n.control] = start
	}
	label, value := cmp.Or(n.label("label"), n.label("onChange")), n.label("value")
	hint := "Enter"
	body := ""
	switch n.Kind {
	case "Details":
		body = "▸ " + label
		if len(n.Children) > 0 {
			body = "▾ " + label
		}
	case "Button":
		body = "[ " + cmp.Or(label, figureText(n.text())) + " ]"
	case "Toggle":
		body = "[ ] " + label
		if n.Props["value"] == true {
			body = "[x] " + label
		}
	case "CheckItem":
		body = "[ ] " + label
		if n.Props["checked"] == true {
			body = "[x] " + label
		}
		if detail := n.label("detail"); detail != "" {
			body += "  " + terminalui.Dim + detail + terminalui.Reset
		}
	case "Input":
		value = strings.ReplaceAll(textsanitize.Safe(uiString(n.Props["value"]), false), "\n", " ")
		hint = "Type"
		if active {
			value += "▏"
		}
		body = strings.TrimSpace(label + "  [" + value + "]")
	case "Slider":
		hint = "←/→"
		lo, hi, _ := n.bounds()
		value += n.unit()
		track := ""
		span := min(20, width-ansi.StringWidth(label+value)-6)
		if span >= 5 {
			pos := int(math.Round((n.Props["value"].(float64) - lo) / (hi - lo) * float64(span-1)))
			track = strings.Repeat("━", pos) + "●" + strings.Repeat("─", span-1-pos) + "  "
		}
		body = strings.TrimSpace(label + "  " + track + value)
	case "Select", "Tabs":
		hint = "←/→"
		options := n.Props["options"].([]any)
		labels, _ := n.Props["labels"].([]any)
		optionLabel := func(i int) string {
			if labels != nil && labels[i] != nil {
				return figureText(uiString(labels[i]))
			}
			return figureText(uiString(options[i]))
		}
		if n.Kind == "Select" {
			title := optionLabel(slices.Index(options, n.Props["value"]))
			body = strings.TrimSpace(label + "  ‹ " + title + " ›")
		} else {
			var tabs []string
			for i, item := range options {
				title := optionLabel(i)
				if item == n.Props["value"] {
					title = "[" + title + "]"
				}
				tabs = append(tabs, title)
			}
			body = strings.TrimSpace(label + "  " + strings.Join(tabs, "  "))
		}
	}
	if active {
		body = l.Theme.Accent() + "\x1b[1m› " + body + terminalui.Reset
		hint += " · Tab next · Esc exit"
	} else if n.control == 0 && l.focus < 0 {
		hint = "Alt+I interact"
	} else {
		hint = ""
	}
	if hint != "" {
		gap := "  "
		if ansi.StringWidth(body+gap+hint) > width {
			gap = "\n"
		}
		body += gap + terminalui.Dim + hint + terminalui.Reset
	}
	return terminalui.Wrap(body, width, false)
}

// projectData captures the validated width-independent chart or table. Unit
// and column labels are repeated per row, so include that expansion in the
// same budget as expression results before painting or committing an edit.
func (n *uiNode) projectData(e *uiEval) bool {
	data, ok := n.Props["data"].([]any)
	if !ok {
		return false
	}
	f := &Figure{Heading: n.label("title")}
	n.display = f
	if len(data) == 0 {
		return true
	}
	if n.Kind == "Table" {
		columns, _ := n.Props["columns"].([]any)
		var keys []string
		for _, col := range columns {
			key, ok := col.(string)
			if !ok || slices.Contains(keys, key) {
				return false
			}
			keys = append(keys, key)
		}
		if n.Props["columns"] == nil {
			first, _ := data[0].(map[string]any)
			keys = slices.Sorted(maps.Keys(first))
		}
		if len(keys) == 0 || len(keys) > 32 {
			return false
		}
		// Narrow tables repeat column names for every row.
		cost := 0
		for _, key := range keys {
			if figureText(key) == "" {
				return false
			}
			cost += len(key) + 16
			f.Columns = append(f.Columns, figureText(key))
		}
		e.space -= cost * len(data)
		if e.space < 0 {
			return false
		}
		for _, item := range data {
			record, ok := item.(map[string]any)
			if !ok {
				return false
			}
			cells := make([]string, len(keys))
			for i, key := range keys {
				if !uiScalar(record[key]) {
					return false
				}
				cells[i] = figureText(uiString(record[key]))
			}
			f.Rows = append(f.Rows, cells)
		}
		return true
	}

	x, xok := n.Props["x"].(string)
	y, yok := n.Props["y"].(string)
	unit := n.unit()
	e.space -= (len(unit) + len(x) + len(y)) * len(data)
	if !xok || !yok || e.space < 0 {
		return false
	}
	var values []float64
	for _, item := range data {
		record, _ := item.(map[string]any)
		label := figureText(uiString(record[x]))
		number, ok := record[y].(float64)
		if !ok || label == "" {
			return false
		}
		values = append(values, number)
		f.Bars = append(f.Bars, FigureBar{Label: label, Value: number, Text: formatDirectNumber(number) + unit})
	}
	if n.Kind != "LineChart" {
		return true
	}
	lo, hi := slices.Min(values), slices.Max(values)
	scale := max(math.Abs(lo), math.Abs(hi))
	var trend strings.Builder
	for _, bar := range f.Bars {
		height := 0
		if hi != lo {
			height = int(math.Round(7 * (bar.Value/scale - lo/scale) / (hi/scale - lo/scale)))
		}
		trend.WriteRune('▁' + rune(height))
		f.Rows = append(f.Rows, []string{bar.Label, bar.Text})
	}
	f.Columns = []string{figureText(x), figureText(y)}
	f.Bars = nil
	f.Lines = []string{trend.String()}
	return true
}
