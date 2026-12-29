// Source: apps/mekugi/internal/router/app_server_btw.go:397:445@[4ded0a4e] side-answer dock painting.
package terminalview

import (
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	conversationmodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
)

type SideFrame struct {
	Rows, CopyAnswer   []string
	AnswerRows, Scroll int
}

// status is renderer-owned text, optionally decorated by the shared animation.
func Side(view conversationmodel.SideView, painter *terminalui.Painter, status string, width, height, scroll int) SideFrame {
	frame := SideFrame{Scroll: scroll}
	if height < 1 {
		return frame
	}
	accent, danger := painter.Theme.Accent(), painter.Theme.Danger()
	color, failure := accent, ""
	if view.Alert {
		color, failure, status = danger, status, "Failed"
	}
	right := ""
	if len(view.History) > 0 {
		right = terminalui.Dim + strconv.Itoa(len(view.History)+1) + " turns" + terminalui.Reset
	}
	inner := max(1, width-4)
	body := max(1, inner-2)
	rows := []string{"  " + terminalui.PanelHeading(color, "/btw", status, right, inner)}
	var gutters []string
	rail := accent + "│" + terminalui.Reset + " "
	// Keep the selection document aligned, without copying the painted gutter.
	add := func(prefix, row string) {
		gutters = append(gutters, prefix)
		frame.CopyAnswer = append(frame.CopyAnswer, row)
	}
	warning := func(message string) {
		if message != "" {
			for _, row := range terminalui.Wrap(textsanitize.Safe(message, false), body, true) {
				add(danger+"│"+terminalui.Reset+" ", danger+strings.TrimPrefix(row, terminalui.Reset)+terminalui.Reset)
			}
		}
	}
	var scope uint64
	exchange := func(question, notice, failure string, items []conversationmodel.Answer) {
		if len(gutters) > 0 {
			add(terminalui.Dim+strings.Repeat("─", inner)+terminalui.Reset, "")
		}
		prefix := terminalui.PromptColor + "❯" + terminalui.Reset + " "
		if question == "" {
			prefix = ""
		}
		for _, row := range terminalui.Wrap(textsanitize.Safe(question, false), body, true) {
			add(prefix, terminalui.Dim+strings.TrimPrefix(row, terminalui.Reset)+terminalui.Reset)
			prefix = "  "
		}
		warning(notice)
		for _, item := range items {
			scope++
			painter.CopyScope = scope
			for _, row := range figureview.Answer(painter, item.Text, body, nil) {
				add(rail, row)
			}
		}
		warning(failure)
	}
	for _, previous := range view.History {
		exchange(previous.Question, previous.AttachmentNotice, previous.Failure, previous.Answer)
	}
	exchange(view.Question, view.AttachmentNotice, failure, view.Answer)
	if view.DraftView != "" {
		for _, row := range figureview.Render(painter, &figureview.Figure{Kind: "ui", Frozen: view.DraftView}, body) {
			add(rail, row)
		}
	}
	frame.AnswerRows = max(0, height-len(rows)-1)
	frame.Scroll = min(frame.Scroll, max(0, len(gutters)-frame.AnswerRows))
	end := len(gutters) - frame.Scroll
	for i := max(0, end-frame.AnswerRows); i < end; i++ {
		rows = append(rows, ansi.Truncate("  "+gutters[i]+frame.CopyAnswer[i], width, ""))
	}
	hint := "/btw follow-up · Esc close"
	if view.Status == conversationmodel.SideCompactionRequired {
		hint = "Esc close · /compact Main, then retry /btw"
	}
	if len(gutters) > frame.AnswerRows {
		hint += " · PgUp/PgDn scroll"
	}
	if view.Truncated {
		hint = "Display truncated · Esc close"
	}
	rows = append(rows, ansi.Truncate("  "+terminalui.Dim+hint+terminalui.Reset, width, "…"))
	frame.Rows = rows[:min(len(rows), height)]
	return frame
}
