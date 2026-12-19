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

type directFigureTrend struct {
	directFigureHeader
	Labels []string `json:"labels"`
	Series []struct {
		Name   string    `json:"name"`
		Values []float64 `json:"values"`
	} `json:"series"`
}

type directFigureDiagram struct {
	directFigureHeader
	Nodes []struct {
		ID     string `json:"id"`
		Label  string `json:"label"`
		Detail string `json:"detail"`
	} `json:"nodes"`
	Edges []struct {
		From  string `json:"from"`
		To    string `json:"to"`
		Label string `json:"label"`
	} `json:"edges"`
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
	case "trend":
		var trend directFigureTrend
		if err := json.Unmarshal([]byte(raw), &trend); err != nil || len(trend.Labels) == 0 || len(trend.Series) == 0 {
			return directFigureFallback(title, "invalid trend payload")
		}
		for _, s := range trend.Series {
			if len(s.Values) != len(trend.Labels) {
				return directFigureFallback(title, "mismatched trend series")
			}
		}
		return formatDirectTrend(trend)
	case "diagram":
		var diagram directFigureDiagram
		if err := json.Unmarshal([]byte(raw), &diagram); err != nil || len(diagram.Nodes) == 0 {
			return directFigureFallback(title, "invalid diagram payload")
		}
		return formatDirectDiagram(diagram)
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

func writeWrappedNote(b *strings.Builder, note string) {
	note = strings.TrimSpace(note)
	if note == "" {
		return
	}
	words := strings.Fields(note)
	line := ""
	for _, w := range words {
		if line == "" {
			line = truncateRunes(w, directFigureWidth)
			continue
		}
		if utf8.RuneCountInString(line)+1+utf8.RuneCountInString(w) <= directFigureWidth {
			line += " " + w
		} else {
			b.WriteByte('\n')
			b.WriteString(line)
			line = truncateRunes(w, directFigureWidth)
		}
	}
	if line != "" {
		b.WriteByte('\n')
		b.WriteString(line)
	}
}

func formatDirectBar(bar directFigureBar) string {
	var b strings.Builder
	b.WriteString(truncateRunes(directFigureHeading(bar.directFigureHeader), directFigureWidth))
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
	writeWrappedNote(&b, bar.Note)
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
	b.WriteString(truncateRunes(directFigureHeading(table.directFigureHeader), directFigureWidth))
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
	writeWrappedNote(&b, table.Note)
	return b.String()
}

func escapeDirectTableCell(s string) string {
	s = strings.ReplaceAll(s, "\r\n", " ")
	s = strings.ReplaceAll(s, "\n", " ")
	return strings.ReplaceAll(s, "|", "\\|")
}

func formatDirectTrend(trend directFigureTrend) string {
	var b strings.Builder
	b.WriteString(truncateRunes(directFigureHeading(trend.directFigureHeader), directFigureWidth))
	b.WriteString("\nInteractive trend chart available in WebUI.")
	unit := strings.TrimSpace(trend.Unit)
	unitSuffix := ""
	if unit != "" {
		unitSuffix = " " + unit
	}
	firstLabel := trend.Labels[0]
	lastLabel := trend.Labels[len(trend.Labels)-1]
	rangeLine := fmt.Sprintf("Points (%d): %s -> %s", len(trend.Labels), firstLabel, lastLabel)
	b.WriteByte('\n')
	b.WriteString(truncateRunes(rangeLine, directFigureWidth))
	for _, s := range trend.Series {
		minV, maxV := s.Values[0], s.Values[0]
		for _, v := range s.Values[1:] {
			if v < minV {
				minV = v
			}
			if v > maxV {
				maxV = v
			}
		}
		first := formatDirectNumber(s.Values[0])
		last := formatDirectNumber(s.Values[len(s.Values)-1])
		line := fmt.Sprintf("- %s: %s -> %s%s (min %s, max %s)",
			strings.TrimSpace(s.Name), first, last, unitSuffix,
			formatDirectNumber(minV), formatDirectNumber(maxV))
		b.WriteByte('\n')
		b.WriteString(truncateRunes(line, directFigureWidth))
	}
	writeWrappedNote(&b, trend.Note)
	return b.String()
}

func formatDirectDiagram(diagram directFigureDiagram) string {
	var b strings.Builder
	b.WriteString(truncateRunes(directFigureHeading(diagram.directFigureHeader), directFigureWidth))
	b.WriteString("\nInteractive directed diagram available in WebUI.")
	nodeLabel := make(map[string]string, len(diagram.Nodes))
	for _, n := range diagram.Nodes {
		label := strings.TrimSpace(n.Label)
		if label == "" {
			label = n.ID
		}
		nodeLabel[n.ID] = label
	}
	if len(diagram.Edges) == 0 {
		for _, n := range diagram.Nodes {
			b.WriteByte('\n')
			b.WriteString(truncateRunes("- "+nodeLabel[n.ID], directFigureWidth))
		}
	} else {
		referenced := make(map[string]bool, len(diagram.Nodes))
		for _, e := range diagram.Edges {
			referenced[e.From] = true
			referenced[e.To] = true
			from := nodeLabel[e.From]
			if from == "" {
				from = e.From
			}
			to := nodeLabel[e.To]
			if to == "" {
				to = e.To
			}
			line := fmt.Sprintf("- %s -> %s", from, to)
			if lbl := strings.TrimSpace(e.Label); lbl != "" {
				line += fmt.Sprintf(" (%s)", lbl)
			}
			b.WriteByte('\n')
			b.WriteString(truncateRunes(line, directFigureWidth))
		}
		var isolated []string
		for _, n := range diagram.Nodes {
			if !referenced[n.ID] {
				isolated = append(isolated, nodeLabel[n.ID])
			}
		}
		if len(isolated) > 0 {
			b.WriteByte('\n')
			b.WriteString(truncateRunes("- Isolated: "+strings.Join(isolated, ", "), directFigureWidth))
		}
	}
	writeWrappedNote(&b, diagram.Note)
	return b.String()
}
