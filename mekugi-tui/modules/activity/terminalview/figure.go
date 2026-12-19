package terminalview

import (
	"math"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func figureRows(f *presentation.Figure, available int) []string {
	width := max(1, min(76, available))
	var lines []string
	write := func(s string) { lines = append(lines, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	write(f.Heading)
	for _, line := range f.Lines {
		write(line)
	}
	if len(f.Bars) > 0 {
		label, value, peak := 0, 0, 0.0
		for _, b := range f.Bars {
			label = max(label, ansi.StringWidth(b.Label))
			value = max(value, ansi.StringWidth(b.Text))
			peak = max(peak, math.Abs(b.Value))
		}
		room := min(32, width-label-value-2)
		stacked := room < 8 || width < 40
		if stacked {
			room = min(32, width-value-1)
		}
		for _, b := range f.Bars {
			if width < 24 || room < 4 {
				write(b.Label + ": " + b.Text)
				continue
			}
			prefix := ""
			if stacked {
				write(b.Label)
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
	if len(f.Columns) > 0 {
		widths := make([]int, len(f.Columns))
		rows := append([][]string{f.Columns}, f.Rows...)
		for _, row := range rows {
			for i, s := range row {
				widths[i] = max(widths[i], ansi.StringWidth(strings.ReplaceAll(s, "|", "\\|")))
			}
		}
		// Share the remaining cells among long columns, preserving short columns.
		budget := width - 3*len(widths) - 1
		if width < 24 || budget < 6*len(widths) {
			for i, row := range f.Rows {
				write("#" + strconv.Itoa(i+1))
				for j, s := range row {
					write(f.Columns[j] + ": " + s)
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
					cells[i] = strings.Split(ansi.Hardwrap(strings.ReplaceAll(s, "|", "\\|"), widths[i], true), "\n")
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
					lines = append(lines, line)
				}
			}
		}
	}
	if f.Note != "" {
		write(f.Note)
	}
	return lines
}
