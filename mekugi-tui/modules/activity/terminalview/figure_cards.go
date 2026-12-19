package terminalview

import (
	json "encoding/json/v2"
	"net/url"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type figureCard struct {
	Title       string   `json:"title"`
	Headline    string   `json:"headline"`
	Badge       string   `json:"badge"`
	Description string   `json:"description"`
	Metadata    []string `json:"metadata"`
	Thumbnail   *struct {
		Alt string `json:"alt"`
	} `json:"thumbnail"`
	Facts []struct {
		Label string `json:"label"`
		Value string `json:"value"`
	} `json:"facts"`
	Links []presentation.FigureSource `json:"links"`
}

func cardText(s string) string {
	return strings.Join(strings.Fields(textsanitize.Safe(s, false)), " ")
}

func (c figureCard) rows(p *Painter, width, index, columns int) []string {
	title := cardText(c.Title)
	if title == "" || len(c.Facts) > 8 || len(c.Metadata) > 6 || len(c.Links) > 4 {
		return nil
	}
	if c.Badge != "" {
		title += " [" + cardText(c.Badge) + "]"
	}
	var lines []string
	scope := terminalui.CopyID(c.Title, p.CopyScope+uint64(index))
	appendField := func(text, wrapped string) {
		rows := strings.Split(wrapped, "\n")
		if p.CopySource && !p.LayoutOnly {
			id := terminalui.CopyID(text, scope+uint64(len(lines)))
			source := terminalui.CopyFragment{ID: id, Text: text}
			// Each field is a separate drag target. Annotate adjacent text too:
			// selection skips unannotated content on rows with copy spans.
			if columns > 1 {
				source.Table = id
				source.Align = "l"
			}
			rows = p.CopyWrapped(rows, source, 0)
		}
		lines = append(lines, rows...)
	}
	write := func(s string) {
		if s != "" {
			appendField(s, ansi.Wrap(s, width, ""))
		}
	}
	write(title)
	write(cardText(c.Headline))
	write(cardText(strings.Join(c.Metadata, " · ")))
	write(cardText(c.Description))
	for _, fact := range c.Facts {
		label, value := cardText(fact.Label), cardText(fact.Value)
		if label == "" || value == "" {
			return nil
		}
		write(label + ": " + value)
	}
	if c.Thumbnail != nil {
		alt := cardText(c.Thumbnail.Alt)
		if alt == "" {
			return nil
		}
		write("Image: " + alt)
	}
	for _, link := range c.Links {
		u, err := url.Parse(link.URL)
		if err != nil || u.Scheme != "https" || u.Hostname() == "" || u.User != nil || strings.ContainsAny(link.URL, "\\ ") || cardText(link.URL) != link.URL || cardText(link.Label) == "" {
			return nil
		}
		write(cardText(link.Label))
		appendField(link.URL, ansi.Hardwrap(link.URL, width, true))
	}
	return lines
}

func (p *Painter) cardsRows(f *presentation.Figure, width int) []string {
	var data struct {
		Layout string       `json:"layout"`
		Items  []figureCard `json:"items"`
	}
	if json.Unmarshal([]byte(f.Frozen), &data) != nil || len(data.Items) == 0 || len(data.Items) > 16 {
		return nil
	}
	compare := false
	switch data.Layout {
	case "compare":
		compare = true
	case "", "auto":
		compare = len(data.Items) <= 3
		for _, item := range data.Items {
			compare = compare && item.Headline != ""
		}
	case "profile", "list":
	default:
		return nil
	}
	columns := 1
	if compare {
		columns = max(1, min(len(data.Items), 3, (width+3)/26))
	}
	columnWidth := (width+3)/columns - 3
	var lines []string
	for start := 0; start < len(data.Items); start += columns {
		if start > 0 {
			lines = append(lines, strings.Repeat("─", width))
		}
		var group [][]string
		height := 0
		for i, item := range data.Items[start:min(start+columns, len(data.Items))] {
			rows := item.rows(p, columnWidth, start+i, columns)
			if rows == nil {
				return []string{"Invalid card data"}
			}
			group = append(group, rows)
			height = max(height, len(rows))
		}
		for row := range height {
			var cells []string
			for _, rows := range group {
				cell := ""
				if row < len(rows) {
					cell = rows[row]
				}
				cells = append(cells, cell+strings.Repeat(" ", max(0, columnWidth-ansi.StringWidth(cell))))
			}
			lines = append(lines, strings.TrimRight(strings.Join(cells, " │ "), " "))
		}
	}
	return lines
}
