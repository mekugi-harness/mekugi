package terminalview

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"strings"
	"unicode/utf8"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func (p *Painter) reportRows(f *presentation.Figure, width int) []string {
	var report struct {
		Blocks []jsontext.Value `json:"blocks"`
	}
	if json.Unmarshal([]byte(f.Frozen), &report) != nil || len(report.Blocks) == 0 || len(report.Blocks) > 12 {
		return nil
	}
	var rows []string
	figures := 0
	for i, raw := range report.Blocks {
		var block struct {
			Type    string         `json:"type"`
			Version jsontext.Value `json:"version"`
			Text    string         `json:"text"`
		}
		valid := json.Unmarshal(raw, &block) == nil && block.Version == nil && block.Type != "report"
		prose := block.Type == "text" || block.Type == "heading"
		if !prose {
			figures++
			if figures > 8 {
				return nil
			}
		}
		if i > 0 {
			rows = append(rows, "")
		}
		if valid && !prose {
			child := presentation.ParseReportLeaf(string(raw))
			painter := *p
			painter.CopyScope = terminalui.CopyID(f.Heading, p.CopyScope+uint64(i)+1)
			rows = append(rows, painter.figureRows(child, width)...)
			continue
		}
		line := "Report block unavailable"
		if valid && strings.TrimSpace(block.Text) != "" && utf8.RuneCountInString(block.Text) <= 2000 {
			line = textsanitize.Safe(block.Text, false)
			if block.Type == "heading" {
				line = "## " + line
			}
		}
		rows = append(rows, strings.Split(ansi.Wrap(line, width, ""), "\n")...)
	}
	return rows
}
