// Source: apps/mekugi/internal/router/composer_selection.go:72:124@[e9da429a] quoted selection attachments.
package composer

import (
	"fmt"

	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/sourcekind"
)

const SelectionPrefix = "[Selected "
const UserSelectionsPrefix = "\n\n---\nUser selections:\n"

// ParsedSelection represents one entry decoded from a UserSelections appendix.
type ParsedSelection struct {
	Label  string
	Source string
	Text   string
}

func splitSelectionHeader(header string) (label, source string) {
	if idx := strings.LastIndex(header, " ("); idx > 0 && strings.HasSuffix(header, ")") {
		return header[:idx], header[idx+2 : len(header)-1]
	}
	return header, ""
}

// ParseUserSelections decodes a UserSelectionsPrefix appendix into individual
// entries so queued drafts can rehydrate editable Selection tokens.
func ParseUserSelections(appendix string) ([]ParsedSelection, string) {
	body, ok := strings.CutPrefix(appendix, UserSelectionsPrefix)
	if !ok {
		return nil, appendix
	}
	lines := strings.Split(body, "\n")
	var items []ParsedSelection
	var unmatched []string
	for i := 0; i < len(lines); {
		line := lines[i]
		if !strings.HasPrefix(line, "- ") {
			if line != "" {
				unmatched = append(unmatched, line)
			}
			i++
			continue
		}
		rest := line[2:]
		if strings.HasSuffix(rest, ":") && i+1 < len(lines) && strings.HasPrefix(lines[i+1], "  ```") {
			open := lines[i+1][2:]
			fenceLen := 0
			for fenceLen < len(open) && open[fenceLen] == '`' {
				fenceLen++
			}
			closing := "  " + strings.Repeat("`", fenceLen)
			end := -1
			for j := i + 2; j < len(lines); j++ {
				if lines[j] == closing {
					end = j
					break
				}
			}
			if end >= 0 {
				content := make([]string, 0, end-(i+2))
				for j := i + 2; j < end; j++ {
					content = append(content, strings.TrimPrefix(lines[j], "  "))
				}
				label, source := splitSelectionHeader(strings.TrimSuffix(rest, ":"))
				items = append(items, ParsedSelection{Label: label, Source: source, Text: strings.Join(content, "\n")})
				i = end + 1
				continue
			}
		}
		if header, val, found := strings.Cut(rest, ": "); found && header != "" {
			label, source := splitSelectionHeader(header)
			items = append(items, ParsedSelection{Label: label, Source: source, Text: val})
			i++
			continue
		}
		unmatched = append(unmatched, line)
		i++
	}
	if len(unmatched) == 0 {
		return items, ""
	}
	return items, UserSelectionsPrefix + strings.Join(unmatched, "\n")
}

// UserSelections appends supplied text as ordinary Markdown in the user's input.
func (d Draft) UserSelections() string {
	var text strings.Builder
	appendSelection := func(label, source, body string) {
		if text.Len() == 0 {
			text.WriteString(UserSelectionsPrefix)
		}
		fmt.Fprintf(&text, "- %s:", label)
		format, _ := sourcekind.Classify(source)
		if !strings.ContainsAny(body, "\r\n") && format.Language == "" && !strings.HasPrefix(strings.ToLower(label), "diff") {
			text.WriteString(" " + body + "\n")
			return
		}
		longest, run := 0, 0
		for _, character := range body {
			if character == '`' {
				run++
				longest = max(longest, run)
			} else {
				run = 0
			}
		}
		fence := strings.Repeat("`", max(3, longest+1))
		text.WriteString("\n  " + fence + format.Language + "\n  ")
		text.WriteString(strings.ReplaceAll(body, "\n", "\n  "))
		if !strings.HasSuffix(body, "\n") {
			text.WriteString("\n  ")
		}
		text.WriteString(fence + "\n")
	}
	for _, selection := range d.Selections {
		label := strings.TrimSuffix(strings.TrimPrefix(d.Text[selection.Start:selection.End], SelectionPrefix), "]")
		appendSelection(label, selection.Source, selection.Text)
	}
	for _, file := range d.Files {
		if file.Source == "upload" {
			appendSelection("Uploaded "+file.Name, "", file.Text)
		}
	}
	return strings.TrimSuffix(text.String(), "\n")
}

// OrphanedSelection returns the first [Selected ...] placeholder in Text that
// is not bound to a non-empty entry in Selections.
func (d Draft) OrphanedSelection() (string, bool) {
	offset := 0
	for offset < len(d.Text) {
		rel := strings.Index(d.Text[offset:], SelectionPrefix)
		if rel < 0 {
			break
		}
		start := offset + rel
		rest := d.Text[start+len(SelectionPrefix):]
		closeIdx := strings.IndexAny(rest, "]\r\n")
		if closeIdx <= 0 || rest[closeIdx] != ']' {
			offset = start + len(SelectionPrefix)
			continue
		}
		end := start + len(SelectionPrefix) + closeIdx + 1
		bound := false
		for _, selection := range d.Selections {
			if selection.Start == start && selection.End == end && strings.TrimSpace(selection.Text) != "" {
				bound = true
				break
			}
		}
		if !bound {
			return d.Text[start:end], true
		}
		offset = end
	}
	return "", false
}

// ValidateSelections rejects drafts containing an unbound [Selected ...]
// placeholder so orphaned markers are never submitted silently.
func (d Draft) ValidateSelections() error {
	if label, ok := d.OrphanedSelection(); ok {
		return fmt.Errorf("the reference %s is missing its selected content; remove it or select the text again before sending", label)
	}
	return nil
}
