package terminalview

import (
	"fmt"
	"math/rand/v2"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// Property test for 752098631c: consecutive completed reasoning entries fold into a single
// summary block in compact mode whose total Thought duration equals the exact sum of entry durations.
func TestPropConsecutiveReasoningFoldsAndSumsDuration(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x75209863, 0x1c000001))
	for i := range 150 {
		count := rng.IntN(6) + 2
		restored := rng.IntN(2) == 0
		var entries []presentation.Entry
		var wantThought time.Duration
		for k := range count {
			seq := uint64(k + 1)
			dur := time.Duration(rng.IntN(15)+1) * time.Second
			wantThought += dur
			title := fmt.Sprintf("Step %d", k+1)
			entries = append(entries, presentation.Entry{
				Seq:          seq,
				Agent:        "Main",
				Kind:         "reasoning",
				Restored:     restored,
				Live:         !restored,
				ItemComplete: true,
				Values: []presentation.Value{{
					Kind:    "summary",
					Source:  seq,
					Label:   title,
					Body:    "**" + title + "**\n\nBody text.",
					Thought: dur,
				}},
			})
		}
		v := NewView()
		v.Conversation = true
		v.Painter.Theme = diffrender.DarkTheme
		v.Expansion = 0
		v.Update(&presentation.Publication{Entries: entries}, Display{})
		_ = v.RenderConversation(80)

		summaryRuns := 0
		for _, run := range v.Runs {
			if len(run.Blocks) == 0 || run.Blocks[0].Kind != "summary" {
				continue
			}
			summaryRuns++
			if len(run.Blocks) != 1 {
				t.Fatalf("case %d (count=%d): expected 1 folded summary block, got %d", i, count, len(run.Blocks))
			}
			if run.Blocks[0].Thought != wantThought {
				t.Fatalf("case %d (count=%d): folded Thought=%v, want %v", i, count, run.Blocks[0].Thought, wantThought)
			}
		}
		if summaryRuns != 1 {
			t.Fatalf("case %d (count=%d): expected 1 summary run, got %d", i, count, summaryRuns)
		}
	}
}

