package launch

import (
	"encoding/json"
	"fmt"
	"math"
	"strconv"
	"strings"
	"unicode/utf8"
)

const directFigureWidth = 76

type directFigureHeader struct {
	Version *int   `json:"version"`
	Type    string `json:"type"`
	Title   string `json:"title"`
	Unit    string `json:"unit"`
	Note    string `json:"note"`
}

type directFigureBar struct {
	directFigureHeader
	Items []struct {
		Label string  `json:"label"`
		Value float64 `json:"value"`
	} `json:"items"`
}

type directFigureTable struct {
	directFigureHeader
	Columns []string `json:"columns"`
	Rows    [][]any  `json:"rows"`
}

func formatDirectFigure(raw string) string {
	var head directFigureHeader
	if err := json.Unmarshal([]byte(raw), &head); err != nil {
		return "Figure unavailable (invalid payload)"
	}
	version := 1
	if head.Version != nil {
		version = *head.Version
	}
	title := strings.TrimSpace(head.Title)
	if version != 1 {
		if title != "" {
			return fmt.Sprintf("Figure: %s (unsupported schema v%d)", title, version)
		}
		return fmt.Sprintf("Figure unavailable (unsupported schema v%d)", version)
	}
	switch head.Type {
	case "bar":
		var bar directFigureBar
		if err := json.Unmarshal([]byte(raw), &bar); err != nil || len(bar.Items) == 0 {
			return directFigureFallback(title, "invalid bar payload")
		}
		return formatDirectBar(bar)
	case "table":
		var table directFigureTable
		if err := json.Unmarshal([]byte(raw), &table); err != nil || len(table.Columns) == 0 {
			return directFigureFallback(title, "invalid table payload")
		}
		return formatDirectTable(table)
	default:
		return directFigureFallback(title, fmt.Sprintf("unsupported type %q", head.Type))
	}
}

func directFigureFallback(title, reason string) string {
	if title != "" {
		return fmt.Sprintf("Figure: %s (%s)", title, reason)
	}
	return fmt.Sprintf("Figure unavailable (%s)", reason)
}

func directFigureHeading(h directFigureHeader) string {
	title := strings.TrimSpace(h.Title)
	if title == "" {
		title = "Figure"
	}
	if u := strings.TrimSpace(h.Unit); u != "" {
		return fmt.Sprintf("%s (%s)", title, u)
	}
	return title
}

func formatDirectNumber(v float64) string {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return "?"
	}
	return strconv.FormatFloat(v, 'f', -1, 64)
}

func truncateRunes(s string, max int) string {
	if max <= 0 {
		return ""
	}
	if utf8.RuneCountInString(s) <= max {
		return s
	}
	r := []rune(s)
	if max == 1 {
		return "…"
	}
	return string(r[:max-1]) + "…"
}

func formatDirectBar(bar directFigureBar) string {
	var b strings.Builder
	b.WriteString(directFigureHeading(bar.directFigureHeader))
	maxAbs := 0.0
	labelW := 0
	valW := 0
	unit := strings.TrimSpace(bar.Unit)
	vals := make([]string, len(bar.Items))
	for i, item := range bar.Items {
		if a := math.Abs(item.Value); a > maxAbs {
			maxAbs = a
		}
		if n := utf8.RuneCountInString(item.Label); n > labelW {
			labelW = n
		}
		vs := formatDirectNumber(item.Value)
		if unit != "" {
			vs += " " + unit
		}
		vals[i] = vs
		if n := utf8.RuneCountInString(vs); n > valW {
			valW = n
		}
	}
	if labelW > 24 {
		labelW = 24
	}
	barW := directFigureWidth - labelW - valW - 2
	if barW < 8 {
		barW = 8
	}
	if barW > 32 {
		barW = 32
	}
	for i, item := range bar.Items {
		filled := 0
		if maxAbs > 0 {
			filled = int(math.Round((math.Abs(item.Value) / maxAbs) * float64(barW)))
			if filled == 0 && item.Value != 0 {
				filled = 1
			}
		}
		label := truncateRunes(item.Label, labelW)
		pad := strings.Repeat(" ", labelW-utf8.RuneCountInString(label))
		barStr := strings.Repeat("█", filled)
		b.WriteString(fmt.Sprintf("\n%s%s %s %s", label, pad, barStr, vals[i]))
	}
	if note := strings.TrimSpace(bar.Note); note != "" {
		b.WriteString("\n")
		b.WriteString(note)
	}
	return b.String()
}

func formatDirectCell(v any) string {
	switch x := v.(type) {
	case nil:
		return ""
	case string:
		return x
	case float64:
		return formatDirectNumber(x)
	case bool:
		return strconv.FormatBool(x)
	default:
		return fmt.Sprint(x)
	}
}

func formatDirectTable(table directFigureTable) string {
	var b strings.Builder
	b.WriteString(directFigureHeading(table.directFigureHeader))
	cols := make([]string, len(table.Columns))
	for i, c := range table.Columns {
		cols[i] = escapeDirectTableCell(c)
	}
	b.WriteString("\n| ")
	b.WriteString(strings.Join(cols, " | "))
	b.WriteString(" |\n|")
	for range table.Columns {
		b.WriteString(" --- |")
	}
	for _, row := range table.Rows {
		cells := make([]string, len(table.Columns))
		for i := range table.Columns {
			if i < len(row) {
				cells[i] = escapeDirectTableCell(formatDirectCell(row[i]))
			}
		}
		b.WriteString("\n| ")
		b.WriteString(strings.Join(cells, " | "))
		b.WriteString(" |")
	}
	if note := strings.TrimSpace(table.Note); note != "" {
		b.WriteString("\n")
		b.WriteString(note)
	}
	return b.String()
}

func escapeDirectTableCell(s string) string {
	s = strings.ReplaceAll(s, "\r\n", " ")
	s = strings.ReplaceAll(s, "\n", " ")
	return strings.ReplaceAll(s, "|", "\\|")
}
