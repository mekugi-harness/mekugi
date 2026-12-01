package binding

import "testing"

func TestQuestionRepliesRejectsEmptyAndWhitespaceOther(t *testing.T) {
	if got := QuestionReplies("<question_answers>[]</question_answers>"); got != nil {
		t.Fatalf("expected nil for empty replies array, got %+v", got)
	}
	if got := QuestionReplies(`<question_answers>[{"id":"q1","other":"   "}]</question_answers>`); got != nil {
		t.Fatalf("expected nil for whitespace-only other, got %+v", got)
	}
	if got := QuestionReplies(`<question_answers>[{"id":"q1","other":"   ","skipped":true}]</question_answers>`); got != nil {
		t.Fatalf("expected nil for whitespace other combined with skipped, got %+v", got)
	}
	got := QuestionReplies(`<question_answers>[{"id":"q1","choice":1},{"id":"q2","other":"custom"},{"id":"q3","skipped":true}]</question_answers>`)
	if len(got) != 3 || got[0].Choice != 1 || got[1].Other != "custom" || !got[2].Skipped {
		t.Fatalf("unexpected valid replies: %+v", got)
	}
}
