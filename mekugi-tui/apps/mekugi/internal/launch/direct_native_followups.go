package launch

import (
	"cmp"
	"encoding/xml"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/markdownsyntax"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

const followUpStart = "\n<follow_up_actions>"

// Keep a possible trailer out of the streamed Markdown, including when the
// opening tag straddles two deltas. Item completion supplies authoritative text.
func (rec *directItemRecord) appendAgentText(delta string) {
	if strings.HasPrefix(rec.followUpTail, followUpStart) {
		rec.followUpTail += delta
		return
	}
	part := rec.followUpTail + delta
	rec.followUpTail = ""
	if i := strings.Index(part, followUpStart); i >= 0 {
		part, rec.followUpTail = part[:i], part[i:]
	} else if i := strings.LastIndexByte(part, '\n'); i >= 0 && strings.HasPrefix(followUpStart, part[i:]) {
		part, rec.followUpTail = part[:i], part[i:]
	}
	rec.entry.Text += part
}

// Accept only a standalone trailer, not examples, attributes or nested markup.
// Invalid frames remain ordinary text. The label is the entire next user input.
func splitFollowUps(text, thread, turn string) (string, []sessionpresentation.FollowUp) {
	const end = "</follow_up_actions>"
	tail := strings.TrimRightFunc(text, unicode.IsSpace)
	if !strings.HasSuffix(tail, end) {
		return text, nil
	}
	i := strings.Index(tail, followUpStart)
	if i <= 0 || strings.TrimSpace(tail[:i]) == "" || strings.HasPrefix(tail, "<follow_up_actions>") {
		return text, nil
	}
	var fence string
	for line := range strings.SplitSeq(tail[:i], "\n") {
		line = strings.TrimSuffix(line, "\r")
		if fence != "" {
			if markdownsyntax.ClosesFence(line, fence) {
				fence = ""
			}
		} else if marker, ok := markdownsyntax.FenceDelimiter(line); ok {
			fence = marker
		} else if rest := strings.TrimLeft(line, " "); len(line)-len(rest) <= 3 && strings.HasPrefix(rest, "~~~") {
			fence = rest[:len(rest)-len(strings.TrimLeft(rest, "~"))]
		}
	}
	if fence != "" {
		return text, nil
	}
	body := strings.TrimSpace(tail[i+len(followUpStart) : len(tail)-len(end)])
	var choices []sessionpresentation.FollowUp
	for body != "" {
		raw, rest, ok := strings.Cut(body, "</action>")
		value, open := strings.CutPrefix(raw, "<action>")
		if !ok || !open || len(choices) == 3 || strings.ContainsAny(value, "<\r\n") {
			return text, nil
		}
		var label string
		if err := xml.Unmarshal([]byte(raw+"</action>"), &label); err != nil {
			return text, nil
		}
		if strings.ContainsAny(label, "\r\n\u2028\u2029") || textsanitize.Safe(label, false) != label {
			return text, nil
		}
		label = strings.TrimSpace(label)
		if label == "" || utf8.RuneCountInString(label) > 80 {
			return text, nil
		}
		choices = append(choices, sessionpresentation.FollowUp{Thread: thread, Turn: turn, Text: label})
		body = strings.TrimSpace(rest)
	}
	if len(choices) == 0 {
		return text, nil
	}
	return strings.TrimRightFunc(text[:i], unicode.IsSpace), choices
}

func (c *directNativeConnection) setFollowUpsLocked(thread string, choices []sessionpresentation.FollowUp) {
	meta := c.threadMeta[thread]
	if len(meta.followUps) == 0 && len(choices) == 0 {
		return
	}
	meta.followUps = choices
	c.threadMeta[thread] = meta
}

// Both live completion and restored history settle the last assistant item.
// A failed or interrupted turn cannot activate an earlier offer.
func (c *directNativeConnection) finishFollowUpsLocked(thread, turn, status string) {
	var choices []sessionpresentation.FollowUp
	if status == "completed" && turn != "" && (thread == c.mainThread || thread == c.sideThread) {
		items := c.items[thread]
		for i := len(items) - 1; i >= 0 && items[i].turnID == turn; i-- {
			if items[i].itemType == "agentMessage" || items[i].itemType == "userMessage" {
				choices = items[i].followUps
				break
			}
		}
	}
	c.setFollowUpsLocked(thread, choices)
}

func (c *directNativeConnection) availableFollowUpsLocked(thread string) []sessionpresentation.FollowUp {
	choices := c.threadMeta[thread].followUps
	if len(choices) == 0 || c.closed || c.archived || c.ownerThread != "" ||
		(thread != c.mainThread && thread != c.sideThread) ||
		thread != cmp.Or(c.inputThread, c.mainThread) || thread != cmp.Or(c.displayedThread, c.mainThread) ||
		c.activeTurnForLocked(thread) != "" || c.resumeView != nil || len(c.hookReviews) > 0 ||
		(thread == c.mainThread && len(c.mainQueue.pending) != 0) ||
		(thread == c.sideThread && len(c.sideQueue.pending) != 0) {
		return nil
	}
	for _, start := range c.inputTurnStarts {
		if start.threadID == thread {
			return nil
		}
	}
	return choices
}
