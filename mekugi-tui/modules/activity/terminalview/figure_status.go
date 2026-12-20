package terminalview

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"net/url"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type statusItem struct {
	State  string `json:"state"`
	Label  string `json:"label"`
	Detail string `json:"detail"`
}

var statusOrder = [...]string{"failed", "blocked", "running", "pending", "cancelled", "unknown", "skipped", "passed"}

var statusGlyphs = map[string]string{
	"failed": "✗", "blocked": "⊘", "running": "◐", "pending": "○",
	"cancelled": "×", "unknown": "?", "skipped": "↷", "passed": "✓",
}

func statusText(s string) string {
	return strings.Join(strings.Fields(textsanitize.Safe(s, false)), " ")
}

func statusLink(link presentation.FigureSource) string {
	u, err := url.Parse(link.URL)
	label := statusText(link.Label)
	if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil || label == "" || statusText(link.URL) != link.URL {
		return ""
	}
	return label + " " + link.URL
}

type statusData struct {
	Items     []statusItem                `json:"items"`
	Counts    map[string]int              `json:"counts"`
	Aggregate string                      `json:"aggregate"`
	Layout    string                      `json:"layout"`
	Meta      []string                    `json:"meta"`
	Links     []presentation.FigureSource `json:"links"`
}

func (p *Painter) statusRows(f *presentation.Figure, width int) []string {
	if f.Kind == "table" {
		if len(f.Columns) > 0 {
			return nil
		}
		return p.typedTableRows(f.Frozen, f.Heading, width)
	}
	var data statusData
	if json.Unmarshal([]byte(f.Frozen), &data) != nil {
		return nil
	}
	return p.checkRows(data, width)
}

func (p *Painter) checkRows(data statusData, width int) []string {
	if len(data.Items) == 0 || len(data.Items) > 64 || len(data.Meta) > 6 || len(data.Links) > 4 || len(data.Counts) != 9 || data.Counts["total"] != len(data.Items) {
		return nil
	}
	switch data.Layout {
	case "", "auto", "summary", "list":
	case "inline":
		if len(data.Items) != 1 {
			return nil
		}
	default:
		return nil
	}
	var lines []string
	write := func(s string) { lines = append(lines, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	if len(data.Meta) > 0 {
		write(statusText(strings.Join(data.Meta, " · ")))
	}
	stateWidth := 0
	first := ""
	for _, state := range statusOrder {
		count, ok := data.Counts[state]
		if !ok || count < 0 {
			return nil
		}
		if count > 0 {
			stateWidth = max(stateWidth, ansi.StringWidth(statusGlyphs[state]+" "+state))
			if first == "" {
				first = state
			}
		}
	}
	if first != data.Aggregate {
		return nil
	}
	if data.Layout == "summary" || (data.Layout != "list" && len(data.Items) > 1) {
		summary := statusGlyphs[data.Aggregate] + " "
		if data.Aggregate != "passed" {
			summary += data.Aggregate + " · "
		}
		write(summary + strconv.Itoa(data.Counts["passed"]) + "/" + strconv.Itoa(len(data.Items)) + " passed")
	}
	for _, item := range data.Items {
		label := statusText(item.Label)
		if label == "" || statusGlyphs[item.State] == "" {
			return nil
		}
		data.Counts[item.State]--
		state := statusGlyphs[item.State] + " " + item.State
		gap := 2
		if stateWidth+gap+ansi.StringWidth(label) <= width {
			gap += max(0, stateWidth-ansi.StringWidth(state))
		}
		write(state + strings.Repeat(" ", gap) + label)
		if item.Detail != "" {
			write("  " + statusText(item.Detail))
		}
	}
	for state := range statusGlyphs {
		if data.Counts[state] != 0 {
			return nil
		}
	}
	return p.statusLinks(lines, data.Links, width)
}

func (p *Painter) statusLinks(lines []string, links []presentation.FigureSource, width int) []string {
	for i, link := range links {
		text := statusLink(link)
		if text == "" {
			return nil
		}
		rows := strings.Split(ansi.Wrap(text, width, ""), "\n")
		lines = append(lines, p.CopyWrapped(rows, terminalui.CopyFragment{
			ID:   terminalui.CopyID(text, p.CopyScope+uint64(i)+1),
			Text: text,
		}, 0)...)
	}
	return lines
}

func (p *Painter) typedTableRows(raw, heading string, width int) []string {
	var data struct {
		Columns []string       `json:"columns"`
		Rows    [][]statusCell `json:"rows"`
	}
	if json.Unmarshal([]byte(raw), &data) != nil || len(data.Columns) == 0 || len(data.Columns) > 16 || len(data.Rows) == 0 || len(data.Rows) > 256 {
		return nil
	}
	table := presentation.Figure{Heading: heading, Columns: data.Columns}
	for i, col := range table.Columns {
		table.Columns[i] = statusText(col)
		if table.Columns[i] == "" {
			return nil
		}
	}
	for _, row := range data.Rows {
		if len(row) != len(table.Columns) {
			return nil
		}
		cells := make([]string, len(row))
		for i, cell := range row {
			cells[i] = string(cell)
		}
		table.Rows = append(table.Rows, cells)
	}
	return p.appendFigureTable(nil, &table, width)
}

type statusCell string

// Decode directly from the table stream to retain exact numeric tokens.
func (cell *statusCell) UnmarshalJSONFrom(dec *jsontext.Decoder) error {
	switch dec.PeekKind() {
	case 'n', 't', 'f', '0', '"':
		token, err := dec.ReadToken()
		if err != nil {
			return err
		}
		*cell = statusCell(strings.ReplaceAll(textsanitize.Safe(token.String(), false), "\n", " "))
		return nil
	}
	var c struct {
		Kind           string   `json:"kind"`
		State          string   `json:"state"`
		Label          string   `json:"label"`
		URL            string   `json:"url"`
		Value          *float64 `json:"value"`
		Unit           string   `json:"unit"`
		Display        string   `json:"display"`
		Interpretation string   `json:"interpretation"`
	}
	if err := json.UnmarshalDecode(dec, &c); err != nil {
		return err
	}
	label := statusText(c.Label)
	var text string
	switch c.Kind {
	case "status":
		if glyph := statusGlyphs[c.State]; glyph != "" {
			text = strings.TrimSpace(glyph + " " + c.State + " " + label)
		}
	case "link":
		text = statusLink(presentation.FigureSource{Label: label, URL: c.URL})
	case "badge":
		if label != "" {
			text = "[" + label + "]"
		}
	case "value":
		if c.Value == nil {
			return errors.New("missing measurement")
		}
		text = statusText(c.Display)
		if text == "" {
			text = strings.TrimSpace(strconv.FormatFloat(*c.Value, 'f', -1, 64) + " " + statusText(c.Unit))
		}
		switch c.Interpretation {
		case "neutral":
		case "favorable", "unfavorable":
			text += " (" + c.Interpretation + ")"
		default:
			return errors.New("invalid measurement interpretation")
		}
	}
	if text == "" {
		return errors.New("invalid typed cell")
	}
	*cell = statusCell(text)
	return nil
}
