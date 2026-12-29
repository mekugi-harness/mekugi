package figureview

import (
	"math"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

type painter struct {
	*terminalui.Painter
}

// Render lays out a parsed figure at up to available terminal columns.
func Render(p *terminalui.Painter, f *Figure, available int) []string {
	if p == nil {
		p = &terminalui.Painter{}
	}
	if f.Kind == "ui" {
		rows, _ := new(UIState).render(p, f, available, -1, false)
		return rows
	}
	return (&painter{Painter: p}).figureRows(f, available)
}

func (p *painter) figureRows(f *Figure, available int) []string {
	width := max(1, min(76, available))
	var lines []string
	write := func(s string) { lines = append(lines, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	if f.Frozen != "" {
		if body := p.familyRows(f, width); body != nil {
			write(f.Heading)
			lines = append(lines, body...)
			return p.finishFigure(lines, f, width)
		}
		if f.Fallback != "" {
			write("Figure: " + f.Heading + " (" + f.Fallback + ")")
			return lines
		}
	}
	write(f.Heading)
	for _, line := range f.Lines {
		write(line)
	}
	lines = append(lines, figureBars(f.Bars, width)...)
	lines = p.appendFigureTable(lines, f, width)
	return p.finishFigure(lines, f, width)
}

func figureBars(bars []FigureBar, width int) []string {
	var lines []string
	if len(bars) > 0 {
		label, value, peak := 0, 0, 0.0
		for _, b := range bars {
			label = max(label, ansi.StringWidth(b.Label))
			value = max(value, ansi.StringWidth(b.Text))
			peak = max(peak, math.Abs(b.Value))
		}
		room := min(32, width-label-value-2)
		stacked := room < 8 || width < 40
		if stacked {
			room = min(32, width-value-1)
		}
		for _, b := range bars {
			if width < 24 || room < 4 {
				lines = append(lines, terminalui.Wrap(b.Label+": "+b.Text, width, false)...)
				continue
			}
			prefix := ""
			if stacked {
				lines = append(lines, terminalui.Wrap(b.Label, width, false)...)
			} else {
				prefix = b.Label + strings.Repeat(" ", label-ansi.StringWidth(b.Label)+1)
			}
			fill := 0
			if b.Value != 0 {
				fill = max(1, int(math.Round(math.Abs(b.Value)/peak*float64(room))))
			}
			lines = append(lines, prefix+strings.Repeat("█", fill)+strings.Repeat(" ", room-fill+1)+b.Text)
		}
	}
	return lines
}

func (p *painter) appendFigureTable(lines []string, f *Figure, width int) []string {
	if len(f.Columns) > 0 {
		widths := make([]int, len(f.Columns))
		table := terminalui.CopyID(f.Heading, p.CopyScope)
		align := strings.Repeat("l", len(widths))
		// Repeated record labels share Markdown coordinates, but each
		// occurrence is a separate drag target across all its wrapped lines.
		var occurrence uint64
		cell := func(parts []string, text string, r, c int) []string {
			if !p.CopySource || p.LayoutOnly {
				return parts
			}
			occurrence++
			return p.CopyWrapped(parts, terminalui.CopyFragment{
				ID:   terminalui.CopyID(text, table+occurrence),
				Text: text, Table: table, Row: r, Cell: c, Align: align,
			}, 0)
		}
		rule := func(line string) string {
			if !p.CopySource || p.LayoutOnly {
				return line
			}
			fragment := terminalui.CopyFragment{Table: table, Align: align, Rule: true, Width: ansi.StringWidth(line)}
			return terminalui.AttachCopy(line, []terminalui.CopySpan{{CopyFragment: fragment}})
		}
		rows := append([][]string{f.Columns}, f.Rows...)
		for _, row := range rows {
			for i, s := range row {
				widths[i] = max(widths[i], ansi.StringWidth(s))
			}
		}
		// Share the remaining cells among long columns, preserving short columns.
		budget := width - 3*len(widths) - 1
		if width < 24 || budget < 6*len(widths) {
			for i, row := range f.Rows {
				lines = append(lines, rule("#"+strconv.Itoa(i+1)))
				for j, s := range row {
					label := f.Columns[j]
					room := width - ansi.StringWidth(label) - 2
					if room < 4 {
						headers := strings.Split(ansi.Wrap(label, width, ""), "\n")
						lines = append(lines, cell(headers, label, 0, j)...)
						room = width
					}
					parts := cell(strings.Split(ansi.Wrap(s, room, ""), "\n"), s, i+1, j)
					if room != width {
						parts[0] = cell([]string{label}, label, 0, j)[0] + ": " + parts[0]
					}
					lines = append(lines, parts...)
				}
			}
		} else {
			for cap := 1; ; cap++ {
				used := 0
				for _, w := range widths {
					used += min(cap, w)
				}
				if used > budget || cap >= width {
					for i, w := range widths {
						widths[i] = min(w, cap-1)
					}
					break
				}
			}
			for r, row := range rows {
				cells := make([][]string, len(row))
				height := 1
				for i, s := range row {
					cells[i] = cell(strings.Split(ansi.Hardwrap(s, widths[i], true), "\n"), s, r, i)
					height = max(height, len(cells[i]))
				}
				for y := range height {
					line := "|"
					for i, parts := range cells {
						part := ""
						if y < len(parts) {
							part = parts[y]
						}
						line += " " + part + strings.Repeat(" ", widths[i]-ansi.StringWidth(part)+1) + "|"
					}
					lines = append(lines, line)
				}
				if r == 0 {
					line := "|"
					for _, w := range widths {
						line += strings.Repeat("-", w+2) + "|"
					}
					lines = append(lines, rule(line))
				}
			}
		}
	}
	return lines
}
