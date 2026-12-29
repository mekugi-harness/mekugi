package terminalview

import (
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestAnswerPatchesReuseCommittedPrefix(t *testing.T) {
	v := NewView()
	v.Conversation, v.FeedOnly = true, true
	work := 0
	v.Painter.FileLink = func(target string) bool {
		work++
		return true
	}
	render := func(revision uint64, prefix string) string {
		entry := presentation.Entry{
			Seq: 1, Agent: "Main", Kind: "text", Text: prefix, Revision: revision, Live: true, Running: true,
			DraftView: fmt.Sprintf(`{"type":"ui","version":1,"nodes":[{"kind":"Value","props":{"value":"Step %d"}}]}`, revision),
		}
		v.Update(&presentation.Publication{Entries: []presentation.Entry{entry}}, Display{Caller: "/root"})
		return strings.Join(v.Render(74, 14, time.Time{}), "\n")
	}
	const prefix = "[Explanation](/workspace/notes.md)"
	if frame := render(1, prefix); work == 0 || !strings.Contains(frame, "Step 1") {
		t.Fatalf("missing initial view: %s", frame)
	}
	before := work
	for i := uint64(2); i <= 10; i++ {
		if frame := render(i, prefix); work != before || !strings.Contains(frame, fmt.Sprintf("Step %d", i)) {
			t.Fatalf("prefix was repainted or patch was lost (%d -> %d): %s", before, work, frame)
		}
	}
	if frame := render(11, prefix+"\nMore"); work == before || !strings.Contains(frame, "More") {
		t.Fatalf("changed prefix was not rendered: %s", frame)
	}
}

func TestAnswerInputKeepsFocusWhenEarlierButtonsDisappear(t *testing.T) {
	v := NewView()
	v.Conversation, v.FeedOnly = true, true
	entry := presentation.Entry{
		Seq: 1, Agent: "Main", Kind: "text", Text: "Branch", Revision: 1, Live: true, Running: true,
		DraftView: `{"version":1,"type":"ui","state":{"branch":""},"nodes":[
			{"kind":"Stack","children":[
				{"kind":"Repeat","props":{"as":"r","data":{"op":"?:","args":[{"ref":"branch"},[],["main"]]}},
				 "children":[{"kind":"Button","props":{"label":"Use main","onClick":"branch","next":{"ref":"r"}}}]},
				{"kind":"Input","props":{"label":"New branch","value":{"ref":"branch"},"onChange":"branch"}}
			]}
		]}`,
	}
	v.Update(&presentation.Publication{Entries: []presentation.Entry{entry}}, Display{Caller: "/root"})
	render := func() string { return strings.Join(v.Render(74, 14, time.Time{}), "\n") }
	frame := render()
	for _, key := range []string{"\x1bi", "\t", "m", "y"} {
		if !v.AnswerKey(key) {
			t.Fatalf("%q escaped to the composer:\n%s", key, frame)
		}
		frame = render()
	}
	if !v.AnswerFocused() || strings.Contains(frame, "Use main") || !strings.Contains(frame, "my▏") {
		t.Fatalf("input lost focus:\n%s", frame)
	}
}
