package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"net/http"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/codexbinding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

const (
	asyncQuestionTool        = "request_user_input_async"
	legacyQuestionReplyStart = "<send_user_message_question_reply>"
	legacyQuestionReplyEnd   = "</send_user_message_question_reply>"
)

type legacyQuestionReply struct {
	itemID string
	index  int
	text   string
	answer string
}

// Read both legacy envelope shapes, but recognize only the fabricated
// terminal tuple. An ordinary message with a malformed tuple stays visible.
func parseLegacyQuestionReplies(text string) []legacyQuestionReply {
	text = strings.TrimSpace(text)
	if strings.HasPrefix(text, "# Context from my IDE setup:\n") {
		at := strings.LastIndex(text, "\n## My request for Codex:\n")
		if at < 0 {
			return nil
		}
		text = strings.TrimSpace(text[at+len("\n## My request for Codex:\n"):])
	}
	payload, ok := strings.CutPrefix(text, legacyQuestionReplyStart)
	if !ok {
		return nil
	}
	payload, ok = strings.CutSuffix(payload, legacyQuestionReplyEnd)
	if !ok {
		return nil
	}
	type wireReply struct {
		ID       string `json:"questionItemId"`
		Question string `json:"question"`
		Answer   string `json:"answer"`
	}
	var records []wireReply
	if json.Unmarshal([]byte(payload), &records) != nil {
		var single wireReply
		if json.Unmarshal([]byte(payload), &single) != nil {
			return nil
		}
		records = []wireReply{single}
	}
	replies := make([]legacyQuestionReply, 0, len(records))
	for _, record := range records {
		var tuple [3]jsontext.Value
		if record.Answer == "" || json.Unmarshal([]byte(record.ID), &tuple) != nil {
			return nil
		}
		itemID := decodeJSONString(tuple[1])
		var index int
		if decodeJSONString(tuple[0]) != asyncQuestionTool || itemID == "" ||
			tuple[2].Kind() != '0' || json.Unmarshal(tuple[2], &index) != nil || index < 0 {
			return nil
		}
		replies = append(replies, legacyQuestionReply{itemID: itemID, index: index, text: record.Question, answer: record.Answer})
	}
	return replies
}

type directQuestionRef struct {
	record *directItemRecord
	index  int
}

// Async replies are user input, so only Main and the open One-off can receive
// them. Retained questions on read-only threads still settle in the transcript.
func (c *directNativeConnection) questionAvailableLocked(req *directPendingServerRequest) bool {
	return req.question != nil && (req.question.Sync ||
		req.threadID != "" && (req.threadID == c.mainThread || req.threadID == c.sideThread))
}

func (c *directNativeConnection) observeAsyncQuestionsLocked(rec *directItemRecord, item string, questions []binding.Question) {
	if rec.asyncQuestion == nil {
		key := asyncQuestionTool + ":" + rec.threadID + ":" + questions[0].ID
		call := &prompt.CallView{ID: key, Thread: rec.threadID, Turn: rec.turnID, Item: item}
		req := c.requests[key]
		if req == nil {
			req = &directPendingServerRequest{threadID: rec.threadID, turnID: rec.turnID, itemID: rec.id}
			c.requests[key] = req
			c.requestOrder = append(c.requestOrder, key)
		} else {
			// Retain the request handle when a transcript read reconstructs the
			// item while a submission is in flight.
			call.Sent = req.question.Sent
		}
		if c.asyncQuestionRefs == nil {
			c.asyncQuestionRefs = make(map[directItemKey]directQuestionRef)
		}
		for i, question := range questions {
			view := directQuestionView(question)
			view.Pending, view.State = true, "open"
			call.Questions = append(call.Questions, view)
			c.asyncQuestionRefs[directItemKey{rec.threadID, question.ID}] = directQuestionRef{rec, i}
		}
		rec.asyncQuestion, req.question = call, call
	}
	projectAsyncQuestion(rec)
}

func directQuestionView(question binding.Question) prompt.QuestionView {
	view := prompt.QuestionView{ID: question.ID, Header: question.Header, Text: question.Question, Secret: question.IsSecret}
	for _, option := range question.Options {
		view.Choices = append(view.Choices, prompt.Option{
			Label:       option.Label,
			Description: option.Description,
			Preview:     prompt.OptionPreview(option.Preview),
			Recommended: option.Recommended,
		})
	}
	return view
}

// Older messages contain just the plain-text rendering of the questions.
// The structured Asked row still owns those prompts and their answers.
func directQuestionBody(text, firstQuestion string) string {
	if !strings.HasPrefix(text, "```mekugi-view\n") {
		return ""
	}
	if body, _, ok := strings.Cut(text, "\n\n"+firstQuestion); ok {
		return body
	}
	return ""
}

func projectAsyncQuestion(rec *directItemRecord) {
	var states, body []string
	var questions []activity.Question
	for _, q := range rec.asyncQuestion.Questions {
		if !slices.Contains(states, q.State) {
			states = append(states, q.State)
		}
		question := activity.Question{Text: q.Text, State: q.State}
		line := q.Text
		switch {
		case len(q.Answer) > 0:
			question.Answer = strings.Join(q.Answer, "\n\n")
			line += "\n└ " + question.Answer
		case q.Pending && len(q.Choices) > 0:
			labels := make([]string, 0, len(q.Choices))
			for _, choice := range q.Choices {
				labels = append(labels, choice.Label)
			}
			question.Options = strings.Join(labels, " · ")
			line += "\n" + question.Options
		}
		questions = append(questions, question)
		body = append(body, line)
	}
	count := fmt.Sprintf("%d questions", len(questions))
	if len(questions) == 1 {
		count = "1 question"
	}
	rec.entry.Kind = "question"
	rec.entry.Text = count + " · " + strings.Join(states, ", ") + "\n" + strings.Join(body, "\n\n")
	rec.entry.Values = (activity.ItemContent{
		Facts: rec.entry.Facts, Details: &activity.ItemDetails{Questions: questions},
	}).Values()
}

// Resolve through the same record on both local admission and a native echo.
// Echoes can arrive before the RPC returns, or be replayed on a fresh connection.
func (c *directNativeConnection) settleAsyncQuestionsLocked(thread string, replies []binding.QuestionAnswer) (uint64, string) {
	var anchor uint64
	var changed map[*directItemRecord]struct{}
	var parts []string
	for _, reply := range replies {
		ref, ok := c.asyncQuestionRefs[directItemKey{thread, reply.ID}]
		if !ok {
			continue
		}
		rec := ref.record
		if anchor == 0 {
			anchor = rec.seq
		}
		call := rec.asyncQuestion
		q := call.Questions[ref.index]
		if !q.Pending || reply.Choice > len(q.Choices) {
			continue
		}
		q.Pending, q.State = false, "answered"
		switch {
		case reply.Skipped:
			q.State = "skipped"
		case reply.Choice > 0:
			q.Answer = []string{q.Choices[reply.Choice-1].Label}
			if reply.Note != "" {
				q.Answer = append(q.Answer, reply.Note)
			}
		default:
			q.Answer = []string{reply.Other}
		}
		parts = append(parts, formatQuestionReplyAnchorPart(q, reply.Skipped))
		if changed == nil {
			changed = make(map[*directItemRecord]struct{})
		}
		if _, ok := changed[rec]; !ok {
			call.Questions = slices.Clone(call.Questions)
			changed[rec] = struct{}{}
		}
		call.Questions[ref.index] = q
	}
	removed := false
	for rec := range changed {
		call := rec.asyncQuestion
		if !slices.ContainsFunc(call.Questions, func(q prompt.QuestionView) bool { return q.Pending }) {
			delete(c.requests, call.ID)
			removed = true
		}
		projectAsyncQuestion(rec)
		rec.entry.Revision++
	}
	if removed {
		c.requestOrder = slices.DeleteFunc(c.requestOrder, func(id string) bool { return c.requests[id] == nil })
	}
	return anchor, formatQuestionReplyAnchor(parts)
}

func compactInlineRunes(text string, limit int) string {
	single := strings.Join(strings.Fields(text), " ")
	runes := []rune(single)
	if len(runes) <= limit {
		return single
	}
	return strings.TrimRight(string(runes[:max(1, limit-1)]), " ") + "…"
}

func formatQuestionReplyAnchorPart(q prompt.QuestionView, skipped bool) string {
	label := strings.TrimSpace(q.Header)
	if label == "" {
		label = q.Text
	}
	label = compactInlineRunes(label, 48)
	answer := "Answered"
	switch {
	case skipped:
		answer = "Skipped"
	case len(q.Answer) > 0:
		answer = compactInlineRunes(strings.Join(q.Answer, ": "), 72)
	}
	if label == "" {
		return answer
	}
	return label + ": " + answer
}

func formatQuestionReplyAnchor(parts []string) string {
	if len(parts) == 0 {
		return ""
	}
	if len(parts) == 1 {
		return parts[0]
	}
	return fmt.Sprintf("%d questions · %s", len(parts), strings.Join(parts, " · "))
}

// The reply envelope is in the first text part, before image placeholders.
// Retained native user messages concatenate any selection text.
func (c *directNativeConnection) observeQuestionReplyLocked(thread string, parts []directUserMessagePart) (anchor uint64, summary, unmatched string, recognized bool) {
	if len(parts) == 0 || parts[0].Type != "text" {
		return 0, "", "", false
	}
	for _, part := range parts[1:] {
		if part.Type == "image" || part.Type == "localImage" ||
			part.Type == "text" && strings.HasPrefix(part.Text, composer.UserSelectionsPrefix) {
			continue
		}
		return 0, "", "", false
	}
	message := parts[0].Text
	if before, _, ok := strings.Cut(message, binding.QuestionReplyEnd+composer.UserSelectionsPrefix); ok {
		message = before + binding.QuestionReplyEnd
	}
	if replies := binding.QuestionReplies(message); len(replies) > 0 {
		anchor, summary = c.settleAsyncQuestionsLocked(thread, replies)
		return anchor, summary, "", true
	}
	legacy := parseLegacyQuestionReplies(message)
	if len(legacy) == 0 {
		return 0, "", "", false
	}
	replies := make([]binding.QuestionAnswer, 0, len(legacy))
	var saved []string
	for _, reply := range legacy {
		if id := legacyQuestionID(c.items[thread], reply); id != "" {
			replies = append(replies, binding.QuestionAnswer{ID: id, Other: reply.answer})
		} else if reply.text != "" {
			saved = append(saved, "> "+reply.text+"\n\n"+reply.answer)
		} else {
			saved = append(saved, reply.answer)
		}
	}
	anchor, summary = c.settleAsyncQuestionsLocked(thread, replies)
	return anchor, summary, strings.Join(saved, "\n\n"), true
}

func legacyQuestionID(items []*directItemRecord, reply legacyQuestionReply) string {
	var fallback string
	var ambiguous bool
	for _, rec := range slices.Backward(items) {
		call := rec.asyncQuestion
		if call == nil {
			continue
		}
		if reply.index >= len(call.Questions) {
			if call.Item == reply.itemID {
				return ""
			}
			continue
		}
		question := call.Questions[reply.index]
		if call.Item == reply.itemID {
			return question.ID
		}
		// Older history may synthesize an item ID. The old sender saved up to
		// 512 bytes of question text, with line breaks replaced by spaces.
		if reply.text != "" {
			label := strings.ToValidUTF8(question.Text[:min(512, len(question.Text))], "")
			label = strings.ReplaceAll(strings.ReplaceAll(label, "\n", " "), "\r", " ")
			if reply.text == question.Text || reply.text == label {
				ambiguous = ambiguous || fallback != ""
				fallback = question.ID
			}
		}
	}
	if ambiguous {
		return ""
	}
	return fallback
}

// Called with the connection lock held. Async answers are regular native user
// input, not a response to an app-server JSON-RPC request.
func (c *directNativeConnection) answerAsyncQuestions(ctx context.Context, in sessionapi.NativeAnswers, req *directPendingServerRequest) error {
	if len(c.hookReviews) != 0 {
		c.mu.Unlock()
		return errHookReviewPending
	}
	if req.question.Sent {
		c.mu.Unlock()
		return &sessionapi.NativeFailure{Status: http.StatusConflict, Reason: "question answers are already settling"}
	}
	replies, input, err := asyncQuestionInput(req.question, in.Answers)
	if err != nil {
		c.mu.Unlock()
		return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: err.Error()}
	}
	if len(replies) == 0 {
		c.mu.Unlock()
		return nil
	}
	thread := req.threadID
	turn := c.activeTurnForLocked(thread)
	req.question.Sent = true
	c.mu.Unlock()

	if turn != "" {
		err = c.wire.Call(ctx, "turn/steer", map[string]any{
			"threadId": thread, "input": input, "expectedTurnId": turn,
		}, nil)
	} else {
		err = c.startInputTurn(ctx, thread, input)
	}
	c.mu.Lock()
	if c.requests[in.Call] == req {
		req.question.Sent = false
		if err == nil {
			c.settleAsyncQuestionsLocked(thread, replies)
		}
		c.publishLocked()
	}
	c.mu.Unlock()
	if refusal, ok := errors.AsType[*nativeAppServerRPCError](err); ok {
		switch refusal.Code {
		case -32600, -32602:
			return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: refusal.Error()}
		}
	}
	return err
}

func asyncQuestionInput(call *prompt.CallView, answers []sessionapi.NativeQuestionAnswer) ([]binding.QuestionAnswer, []map[string]any, error) {
	replies := make([]binding.QuestionAnswer, 0, len(answers))
	seen := make(map[string]bool, len(answers))
	var attachments composer.Draft
	for _, answer := range answers {
		index := slices.IndexFunc(call.Questions, func(q prompt.QuestionView) bool { return q.ID == answer.Question })
		if index < 0 || !call.Questions[index].Pending || seen[answer.Question] {
			return nil, nil, prompt.ErrQuestionUnavailable
		}
		seen[answer.Question] = true
		reply := binding.QuestionAnswer{ID: answer.Question, Skipped: answer.Skip}
		if !answer.Skip {
			question := call.Questions[index]
			if answer.Choice < 0 || answer.Choice > len(question.Choices) {
				return nil, nil, prompt.ErrQuestionUnavailable
			}
			draft := answer.Draft
			text := draft.Text
			note := answer.Note
			if len(draft.Images) > 0 {
				// Number image references across the compact answers in the
				// same order as their separate native image inputs.
				for i, image := range slices.Backward(draft.Images) {
					text = text[:image.Start] + fmt.Sprintf("[Image %d]", len(attachments.AnswerImages)+i+1) + text[image.End:]
				}
				if note == draft.Text {
					note = text
				}
				for _, image := range draft.Images {
					attachments.AnswerImages = append(attachments.AnswerImages, image.Path)
				}
			}
			if answer.Choice < len(question.Choices) {
				reply.Choice, reply.Note = answer.Choice+1, strings.TrimSpace(note)
			} else {
				reply.Other = strings.TrimSpace(text)
				if reply.Other == "" {
					return nil, nil, prompt.ErrEmptyAnswer
				}
			}
			attachments.AnswerImages = append(attachments.AnswerImages, draft.AnswerImages...)
			attachments.AnswerSelections += draft.AnswerSelections + draft.UserSelections()
		}
		replies = append(replies, reply)
	}
	if len(replies) == 0 {
		return nil, nil, nil
	}
	encoded, err := binding.EncodeQuestionReplies(replies)
	if err != nil {
		return nil, nil, fmt.Errorf("encode question answers: %w", err)
	}
	attachments.Text = encoded
	return replies, codexbinding.Input(attachments), nil
}
