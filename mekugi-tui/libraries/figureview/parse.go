package figureview

import (
	"cmp"
	json "encoding/json/v2"
	"fmt"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"unicode"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

type FigureSource struct {
	Label string `json:"label"`
	URL   string `json:"url"`
}

// Figure retains immutable, width-independent data for transcript reflow.
type Figure struct {
	Kind, Frozen, Fallback string
	Sources                []FigureSource
	Heading, Note          string
	Bars                   []FigureBar
	Lines                  []string
	Columns                []string
	Rows                   [][]string
}

type FigureBar struct {
	Label, Text string
	Value       float64
}

type directFigureHeader struct {
	Sources []FigureSource `json:"sources"`
	Version *int           `json:"version"`
	Type    string         `json:"type"`
	Title   string         `json:"title"`
	Unit    string         `json:"unit"`
	Note    string         `json:"note"`
}

type directFigureBar struct {
	directFigureHeader
	Items []struct {
		Label string   `json:"label"`
		Value *float64 `json:"value"`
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
		Name   string     `json:"name"`
		Values []*float64 `json:"values"`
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

func figureText(s string) string {
	return strings.Join(strings.Fields(textsanitize.Safe(s, false)), " ")
}

// Parse projects a frozen transcript item for width-independent reflow.
func Parse(raw string) *Figure {
	return parseFigure(raw, false)
}

// parseReportLeaf inherits the report version without rewriting frozen JSON.
// The report decoder has already rejected explicit versions and nested reports.
func parseReportLeaf(raw string) *Figure {
	return parseFigure(raw, true)
}

func hasExtendedFigureFields(raw string) bool {
	for _, key := range []string{`"better"`, `"delta"`, `"display"`, `"interpretation"`, `"direction"`, `"role"`, `"tone"`, `"style"`, `"layout"`, `"kind"`} {
		if strings.Contains(raw, key) {
			return true
		}
	}
	return false
}

func parseFigure(raw string, embedded bool) *Figure {
	var h directFigureHeader
	if len(raw) > 65536 || json.Unmarshal([]byte(raw), &h) != nil {
		return &Figure{Heading: "Figure unavailable (invalid payload)"}
	}
	if embedded {
		version := 1
		h.Version = &version
	}
	title, unit := figureText(h.Title), figureText(h.Unit)
	fallback := func(reason string) *Figure {
		label := "Figure unavailable"
		if title != "" {
			label = "Figure: " + title
		}
		return &Figure{Heading: label + " (" + reason + ")"}
	}
	if h.Version != nil && *h.Version != 1 {
		return fallback(fmt.Sprintf("unsupported schema v%d", *h.Version))
	}
	if h.Type == "ui_error" {
		var uiErr struct {
			Error string `json:"error"`
		}
		_ = json.Unmarshal([]byte(raw), &uiErr)
		msg := figureText(uiErr.Error)
		if msg == "" {
			msg = "Invalid mekugi-ui block"
		}
		return &Figure{
			Kind:     "ui_error",
			Frozen:   raw,
			Heading:  "UI render error",
			Fallback: msg,
			Lines:    []string{msg},
		}
	}
	if h.Type == "ui" {
		if embedded || h.Version == nil {
			return fallback("invalid interface")
		}
		return &Figure{Kind: h.Type, Frozen: raw, Heading: title}
	}
	f := &Figure{Heading: cmp.Or(title, "Figure"), Note: figureText(h.Note)}
	original := h.Type == "bar" || h.Type == "table" || h.Type == "trend" || h.Type == "diagram"
	if embedded || !original || len(h.Sources) > 0 || hasExtendedFigureFields(raw) {
		if title == "" || len(h.Sources) > 8 {
			return fallback("invalid figure data")
		}
		for _, source := range h.Sources {
			link, err := url.Parse(source.URL)
			if err != nil || link.Scheme != "https" || link.Hostname() == "" || link.User != nil ||
				strings.ContainsAny(source.URL, "\\ ") || strings.IndexFunc(source.URL, unicode.IsControl) >= 0 ||
				len(source.URL) > 2048 || figureText(source.Label) == "" {
				return fallback("invalid source")
			}
			f.Sources = append(f.Sources, FigureSource{Label: figureText(source.Label), URL: source.URL})
		}
		f.Kind, f.Frozen = h.Type, raw
	}
	suffix := ""
	if unit != "" {
		f.Heading += " (" + unit + ")"
		suffix = " " + unit
	}
	// A v2 family can replace an original shape (for example, grouped bars).
	// Keep the frozen input available to its renderer even if v1 decoding fails.
	if f.Frozen != "" {
		fallback = func(reason string) *Figure {
			return &Figure{Kind: f.Kind, Frozen: raw, Heading: f.Heading, Note: f.Note, Sources: f.Sources, Fallback: reason}
		}
	} else if title != "" && h.Version != nil {
		fallback = func(reason string) *Figure {
			return &Figure{Kind: h.Type, Frozen: raw, Heading: f.Heading, Note: f.Note, Sources: f.Sources, Fallback: reason}
		}
	}
	switch h.Type {
	case "bar":
		var bar directFigureBar
		if json.Unmarshal([]byte(raw), &bar) != nil || len(bar.Items) == 0 {
			return fallback("invalid bar payload")
		}
		for _, item := range bar.Items {
			label := figureText(item.Label)
			if label == "" || item.Value == nil {
				return fallback("invalid bar item")
			}
			f.Bars = append(f.Bars, FigureBar{Label: label, Text: formatDirectNumber(*item.Value) + suffix, Value: *item.Value})
		}
	case "table":
		var table directFigureTable
		if json.Unmarshal([]byte(raw), &table) != nil || len(table.Columns) == 0 || len(table.Rows) == 0 {
			return fallback("invalid table payload")
		}
		for _, col := range table.Columns {
			if figureText(col) == "" {
				return fallback("invalid column")
			}
			f.Columns = append(f.Columns, figureText(col))
		}
		for _, row := range table.Rows {
			if len(row) != len(f.Columns) {
				return fallback("invalid table row")
			}
			cells := make([]string, len(row))
			for i, v := range row {
				switch x := v.(type) {
				case nil:
				case float64:
					cells[i] = formatDirectNumber(x)
				case bool:
					cells[i] = strconv.FormatBool(x)
				case string:
					cells[i] = strings.ReplaceAll(textsanitize.Safe(x, false), "\n", " ")
				default:
					return fallback("invalid table cell")
				}
			}
			f.Rows = append(f.Rows, cells)
		}
	case "trend":
		var trend directFigureTrend
		if json.Unmarshal([]byte(raw), &trend) != nil || len(trend.Labels) == 0 || len(trend.Series) == 0 {
			return fallback("invalid trend payload")
		}
		f.Lines = []string{"Interactive trend chart available in WebUI."}
		f.Columns = []string{"Point"}
		for _, label := range trend.Labels {
			if figureText(label) == "" {
				return fallback("invalid trend label")
			}
			f.Rows = append(f.Rows, []string{figureText(label)})
		}
		for _, series := range trend.Series {
			name := figureText(series.Name)
			if name == "" || len(series.Values) != len(f.Rows) {
				return fallback("mismatched trend series")
			}
			f.Columns = append(f.Columns, name)
			values := make([]float64, len(f.Rows))
			for i, v := range series.Values {
				if v == nil {
					return fallback("invalid trend value")
				}
				values[i] = *v
				f.Rows[i] = append(f.Rows[i], formatDirectNumber(*v))
			}
			if len(values) > 1 {
				f.Lines = append(f.Lines, fmt.Sprintf("- %s: %s -> %s%s (min %s, max %s)", name, formatDirectNumber(values[0]), formatDirectNumber(values[len(values)-1]), suffix, formatDirectNumber(slices.Min(values)), formatDirectNumber(slices.Max(values))))
			}
		}
	case "diagram":
		var diagram directFigureDiagram
		if json.Unmarshal([]byte(raw), &diagram) != nil || len(diagram.Nodes) == 0 || diagram.Edges == nil {
			return fallback("invalid diagram payload")
		}
		labels := map[string]string{}
		incoming := map[string]int{}
		next := map[string][]string{}
		for _, n := range diagram.Nodes {
			if figureText(n.ID) == "" || labels[n.ID] != "" || figureText(n.Label) == "" {
				return fallback("invalid diagram node")
			}
			labels[n.ID] = figureText(n.Label)
		}
		f.Lines = []string{"Interactive directed diagram available in WebUI."}
		for _, e := range diagram.Edges {
			if labels[e.From] == "" || labels[e.To] == "" || e.From == e.To {
				return fallback("invalid diagram edge")
			}
			incoming[e.To]++
			next[e.From] = append(next[e.From], e.To)
			line := "- " + labels[e.From] + " -> " + labels[e.To]
			if label := figureText(e.Label); label != "" {
				line += " (" + label + ")"
			}
			f.Lines = append(f.Lines, line)
		}
		for _, n := range diagram.Nodes {
			isolated := incoming[n.ID] == 0 && len(next[n.ID]) == 0
			detail := figureText(n.Detail)
			if !isolated && detail == "" {
				continue
			}
			line := "- "
			if isolated && len(diagram.Edges) > 0 {
				line += "Isolated: "
			}
			line += labels[n.ID]
			if detail != "" {
				line += ": " + detail
			}
			f.Lines = append(f.Lines, line)
		}
	default:
		return fallback("unsupported figure type")
	}
	return f
}

func formatDirectNumber(v float64) string { return strconv.FormatFloat(v, 'g', -1, 64) }
