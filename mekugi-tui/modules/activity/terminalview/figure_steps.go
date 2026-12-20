package terminalview

import (
	json "encoding/json/v2"
	"fmt"
	"strings"
	"unicode/utf8"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func (p *Painter) stepsRows(f *presentation.Figure, width int) []string {
	var data struct {
		Items []struct {
			Title      string `json:"title"`
			Text       string `json:"text"`
			Code       string `json:"code"`
			Diagnostic string `json:"diagnostic"`
			Tone       string `json:"tone"`
		} `json:"items"`
	}
	if json.Unmarshal([]byte(f.Frozen), &data) != nil || len(data.Items) < 1 || len(data.Items) > 16 {
		return nil
	}
	var rows []string
	for i, step := range data.Items {
		if strings.TrimSpace(step.Title) == "" || (strings.TrimSpace(step.Code) == "" && strings.TrimSpace(step.Text) == "") ||
			utf8.RuneCountInString(step.Title) > 200 || utf8.RuneCountInString(step.Text) > 2000 ||
			utf8.RuneCountInString(step.Code) > 2048 || utf8.RuneCountInString(step.Diagnostic) > 500 {
			return nil
		}
		title := step.Title
		switch step.Tone {
		case "", "neutral":
		case "error", "warning", "info", "success":
			title += " [" + step.Tone + "]"
		default:
			return nil
		}
		if i > 0 {
			rows = append(rows, "↓")
		}
		for _, line := range []string{fmt.Sprintf("%d. %s", i+1, title), step.Text} {
			if line != "" {
				rows = append(rows, strings.Split(ansi.Wrap(textsanitize.Safe(line, false), width, ""), "\n")...)
			}
		}
		// Preserve spaces across soft wraps. Never pass terminal controls through.
		for j, line := range []string{step.Code, step.Diagnostic} {
			if line == "" {
				continue
			}
			indent := strings.Repeat(" ", min(2, max(0, width-2)))
			source := textsanitize.Safe(line, false)
			parts := strings.Split(ansi.Hardwrap(source, width-len(indent), true), "\n")
			for n, part := range parts {
				prefix := indent
				if j == 1 && n == 0 && len(indent) == 2 {
					prefix = "! "
				}
				parts[n] = prefix + part
			}
			rows = append(rows, p.CopyWrapped(parts, terminalui.CopyFragment{
				ID:   terminalui.CopyID(source, p.CopyScope+uint64(2*i+j)+1),
				Text: source, Code: true,
			}, len(indent))...)
		}
	}
	return rows
}
