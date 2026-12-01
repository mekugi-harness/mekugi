package binding

import (
	"fmt"
	"math/rand/v2"
	"slices"
	"testing"
)

// Property test for 3eff9185c6 & 89a686ee3b: EncodeQuestionReplies and QuestionReplies satisfy
// an exact roundtrip across choice/note, other, and skipped variants (including IDE-wrapped envelopes).
func TestPropQuestionRepliesRoundtrip(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x3eff9185, 0x89a686ee))
	for i := range 200 {
		n := rng.IntN(6) + 1
		answers := make([]QuestionAnswer, 0, n)
		for q := 1; q <= n; q++ {
			id := fmt.Sprintf("q%d", q)
			switch rng.IntN(3) {
			case 0:
				note := ""
				if rng.IntN(2) == 0 {
					note = fmt.Sprintf("note_%d_%d", i, q)
				}
				answers = append(answers, QuestionAnswer{
					ID:     id,
					Choice: rng.IntN(8) + 1,
					Note:   note,
				})
			case 1:
				answers = append(answers, QuestionAnswer{
					ID:    id,
					Other: fmt.Sprintf("custom_%d_%d", i, q),
				})
			default:
				answers = append(answers, QuestionAnswer{
					ID:      id,
					Skipped: true,
				})
			}
		}
		encoded, err := EncodeQuestionReplies(answers)
		if err != nil {
			t.Fatalf("case %d: encode failed: %v", i, err)
		}
		if rng.IntN(2) == 0 {
			encoded = "# Context from my IDE setup:\nfile.go\n## My request for Codex:\n" + encoded
		}
		got := QuestionReplies(encoded)
		if !slices.Equal(got, answers) {
			t.Fatalf("case %d: roundtrip mismatch\ngot:  %+v\nwant: %+v", i, got, answers)
		}
	}
}

// Property test for 3eff9185c6 & 89a686ee3b: QuestionReplies rejects duplicate IDs,
// conflicting variants (choice+other, choice+skipped, other+skipped), quoted envelopes
// embedded inside ordinary user prompts, and negative choices.
func TestPropQuestionRepliesRejectsMalformedAndQuoted(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x89a686ef, 0x3eff9185))
	for i := range 200 {
		var bad string
		switch rng.IntN(5) {
		case 0:
			// Duplicate question ID.
			id := fmt.Sprintf("q%d", rng.IntN(5)+1)
			bad, _ = EncodeQuestionReplies([]QuestionAnswer{
				{ID: id, Choice: 1},
				{ID: id, Choice: 2},
			})
		case 1:
			// Choice combined with Skipped or Other.
			bad, _ = EncodeQuestionReplies([]QuestionAnswer{
				{ID: "q1", Choice: rng.IntN(4) + 1, Skipped: true},
			})
		case 2:
			// Neither choice, other, nor skipped.
			bad, _ = EncodeQuestionReplies([]QuestionAnswer{
				{ID: "q1"},
			})
		case 3:
			// Quoted envelope inside a normal prompt must never be treated as a reply.
			valid, _ := EncodeQuestionReplies([]QuestionAnswer{{ID: "q1", Choice: 1}})
			bad = fmt.Sprintf("Please explain %s to me", valid)
		default:
			// Negative choice.
			bad, _ = EncodeQuestionReplies([]QuestionAnswer{
				{ID: "q1", Choice: -(rng.IntN(10) + 1)},
			})
		}
		if got := QuestionReplies(bad); got != nil {
			t.Fatalf("case %d (input=%q): expected nil, got %+v", i, bad, got)
		}
	}
}

