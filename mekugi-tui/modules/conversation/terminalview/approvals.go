// Source: apps/mekugi/internal/router/app_server_approvals.go:502:584@[774b4e24] approval dock rendering.
package terminalview

import (
	"cmp"
	"fmt"
	"slices"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

type ApprovalLayout struct {
	Column  *int
	textTop int
}

// Approvals docks the open approval as a panel: an accent heading naming the
// request, its text, numbered choices with a pointer on the selected one, and
// dim keys. A hidden approval collapses to one reminder row.
func Approvals(d prompt.ApprovalDockView, p *terminalui.Painter, layout *ApprovalLayout, agent string, width, height int) []string {
	if d.Count == 0 || height < 1 {
		return nil
	}
	accent, dim, reset := p.Theme.Accent(), terminalui.Dim, terminalui.Reset
	if !d.Open {
		label := accent + "! " + reset + fmt.Sprintf("%d approval", d.Count)
		if d.Count > 1 {
			label += "s"
		}
		label += " pending" + dim + " · " + reset + accent + "ctrl+b q" + reset + dim + " review" + reset
		padding := min(2, max(0, (width-20)/2))
		return []string{strings.Repeat(" ", padding) + ansi.Truncate(label, width-padding, "…")}
	}
	v := d.Approval
	padding := min(2, max(0, (width-20)/2))
	inner := max(1, width-2*padding)
	state := agent
	if d.Count > 1 {
		state = strings.TrimPrefix(state+fmt.Sprintf(" · 1 of %d", d.Count), " · ")
	}
	if state != "" {
		state = dim + state + reset
	}
	rows := []string{terminalui.PanelHeading(accent, promptText(v.Title), "", state, inner)}
	keys := [][2]string{{fmt.Sprintf("1–%d", len(v.Choices)), "choose"}, {"enter", "confirm"}, {"esc", "hide"}}
	if d.Reason {
		keys = slices.Insert(keys, 1, [2]string{"type", "deny with reason"})
	}
	foot := panelKeys(keys, inner)
	// Choices wrap rather than truncate: a lasting grant's scope is often at
	// the end of its label.
	var choices []string
	for i, choice := range v.Choices {
		var color string
		switch {
		case choice.Approve && choice.Session:
			color = p.Theme.Danger()
		case choice.Approve || choice.Lasting:
			// Hook trust also uses this warning color.
			color = p.Theme.Warning()
		case choice.Deny:
			color = p.Theme.Success()
		}
		choices = append(choices, choiceLines(accent, color, i == v.Selected, i+1, promptText(choice.Label), inner)...)
	}
	var text []string
	for line := range strings.SplitSeq(v.Subject, "\n") {
		text = append(text, promptWrap(textsanitize.Safe(line, false), max(1, inner-2))...)
	}
	for _, detail := range v.Details {
		for _, line := range promptWrap(textsanitize.Safe(detail, false), max(1, inner-2)) {
			text = append(text, dim+line+reset)
		}
	}
	// The request text takes precedence over spacing; it scrolls only when
	// even the unspaced dock cannot hold it.
	fixed := len(rows) + len(choices) + len(foot)
	spaced := fixed+len(text)+3 <= height
	textRoom := height - fixed
	if spaced {
		textRoom -= 3
		rows = append(rows, "")
	}
	if len(text) > textRoom {
		textRoom--
	}
	textRoom = max(1, textRoom)
	layout.textTop = min(layout.textTop, max(0, len(text)-textRoom))
	for _, line := range text[layout.textTop:min(len(text), layout.textTop+textRoom)] {
		rows = append(rows, "  "+line)
	}
	if len(text) > textRoom {
		rows = append(rows, "  "+dim+ansi.Truncate("pgup/pgdn request text", inner-2, "")+reset)
	}
	if spaced {
		rows = append(rows, "")
	}
	rows = append(rows, choices...)
	if spaced {
		rows = append(rows, "")
	}
	rows = append(rows, foot...)
	for i := range rows {
		rows[i] = strings.Repeat(" ", padding) + rows[i]
	}
	return rows[:min(len(rows), height)]
}

// choiceLines keeps the choice's color across wrapped rows. Selection adds
// a pointer and bold weight, using the accent for choices without a color.
func choiceLines(accent, style string, selected bool, number int, label string, width int) []string {
	pointer := "  "
	if selected {
		pointer = accent + "❯" + terminalui.Reset + " "
		style = "\x1b[1m" + cmp.Or(style, accent)
	}
	prefix := fmt.Sprintf("%d. ", number)
	rows := promptWrap(label, max(1, width-2-len(prefix)))
	for i, row := range rows {
		lead := pointer
		if i > 0 {
			lead, prefix = "  ", strings.Repeat(" ", len(prefix))
		}
		if style != "" {
			row = style + prefix + row + terminalui.Reset
		} else {
			row = prefix + row
		}
		rows[i] = lead + row
	}
	return rows
}

// panelKeys lists a docked panel's keys as one dim row, wrapping when narrow.
func panelKeys(keys [][2]string, width int) []string {
	parts := make([]string, len(keys))
	for i, key := range keys {
		parts[i] = key[0] + " " + key[1]
	}
	rows := promptWrap(strings.Join(parts, " · "), width)
	for i, row := range rows {
		rows[i] = terminalui.Dim + row + terminalui.Reset
	}
	return rows
}
