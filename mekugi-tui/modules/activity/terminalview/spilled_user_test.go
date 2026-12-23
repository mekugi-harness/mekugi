package terminalview

import (
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestSpilledUserMessageRendersPreviewMetaAndOpensDetails(t *testing.T) {
	v := NewView()
	v.Conversation = true
	v.FeedOnly = true
	v.Painter.Theme = diffrender.DarkTheme

	chip := "@/tmp/mekugi-session-t1/user_messages/msg-deadbeef"
	entry := activity.Entry{
		Facts: activity.Facts{
			Seq:            7,
			Agent:          "You",
			Kind:           "user",
			Text:           chip,
			Spans:          []activity.TextSpan{{Start: 0, End: len(chip), Kind: activity.FileToken}},
			SpilledPreview: "Refactor the parser to preserve verbatim user messages across restarts…",
			SpilledMeta:    "1.8 KB · 42 lines",
			Observed:       time.Unix(1700000000, 0),
		},
	}
	v.Update(&activity.Publication{Entries: []activity.Entry{entry}}, Display{Caller: "/root"})
	rows := v.Render(96, 10, time.Unix(1700000001, 0))
	plain := ansi.Strip(strings.Join(rows, "\n"))

	if !strings.Contains(plain, chip) {
		t.Fatalf("missing spilled chip %q in:\n%s", chip, plain)
	}
	if !strings.Contains(plain, "1.8 KB · 42 lines") {
		t.Fatalf("missing spilled metadata in:\n%s", plain)
	}
	if !strings.Contains(plain, "Refactor the parser to preserve verbatim user messages") {
		t.Fatalf("missing spilled preview in:\n%s", plain)
	}
	clickRow := -1
	for i, s := range v.FeedSnippets {
		if s.Run == 7 {
			clickRow = v.FeedTop + i
			break
		}
	}
	if clickRow < 0 {
		t.Fatalf("no clickable snippet found in FeedSnippets=%+v", v.FeedSnippets)
	}
	v.FeedRight = 95
	if !v.PointSnippet('\r', clickRow, 4) {
		t.Fatalf("clicking spilled user message did not trigger opening")
	}
	if v.Opening.Detail.Source != 7 {
		t.Fatalf("Opening = %+v, want Detail.Source=7", v.Opening)
	}
	v.SetActiveDetail(v.Opening, true)
	_ = v.Render(96, 10, time.Unix(1700000002, 0))
	if len(v.FeedTargets) != 1 || v.FeedTargets[0].Detail.Source != 7 {
		t.Fatalf("FeedTargets = %+v, want 1 target for source 7", v.FeedTargets)
	}

	fullBody := "Refactor the parser\nline 2\nline 3"
	doc := (&Painter{Theme: diffrender.DarkTheme}).DetailDocument(
		activity.DetailPage{
			Value: activity.Value{
				Source: 7,
				Content: activityfeed.Content{
					Kind:  "user",
					Verb:  "Your message",
					Label: "1.8 KB · 42 lines",
					Body:  fullBody,
				},
			},
		},
		nil,
		nil,
		80,
		-1,
	)
	if !strings.Contains(ansi.Strip(doc.Title), "Your message") || !strings.Contains(ansi.Strip(doc.Title), "1.8 KB · 42 lines") {
		t.Fatalf("dialog title = %q, want Your message · 1.8 KB · 42 lines", ansi.Strip(doc.Title))
	}
	if doc.Text != fullBody {
		t.Fatalf("dialog copy text = %q, want %q", doc.Text, fullBody)
	}
}
