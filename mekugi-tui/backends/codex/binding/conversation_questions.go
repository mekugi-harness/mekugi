package binding

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"
)

type QuestionAnswer struct {
	ID      string `json:"id"`
	Choice  int    `json:"choice,omitzero"`
	Note    string `json:"note,omitzero"`
	Other   string `json:"other,omitzero"`
	Skipped bool   `json:"skipped,omitzero"`
}

const (
	QuestionReplyStart = "<question_answers>"
	QuestionReplyEnd   = "</question_answers>"
)

func EncodeQuestionReplies(answers []QuestionAnswer) (string, error) {
	payload, err := json.Marshal(answers)
	if err != nil {
		return "", err
	}
	return QuestionReplyStart + string(payload) + QuestionReplyEnd, nil
}

// QuestionReplies accepts a complete reply, never an envelope quoted in a prompt.
func QuestionReplies(text string) []QuestionAnswer {
	text = strings.TrimSpace(text)
	if strings.HasPrefix(text, "# Context from my IDE setup:\n") {
		_, request, ok := strings.CutLast(text, "\n## My request for Codex:\n")
		if !ok {
			return nil
		}
		text = strings.TrimSpace(request)
	}
	body, ok := strings.CutPrefix(text, QuestionReplyStart)
	if !ok {
		return nil
	}
	body, ok = strings.CutSuffix(body, QuestionReplyEnd)
	if !ok {
		return nil
	}
	var replies []QuestionAnswer
	if json.Unmarshal([]byte(body), &replies, json.RejectUnknownMembers(true)) != nil || len(replies) == 0 {
		return nil
	}
	seen := make(map[string]bool, len(replies))
	for _, reply := range replies {
		if !reply.validReply() || seen[reply.ID] {
			return nil
		}
		seen[reply.ID] = true
	}
	return replies
}

func (a QuestionAnswer) validReply() bool {
	if a.ID == "" || a.Choice < 0 {
		return false
	}
	if a.Choice > 0 {
		return a.Other == "" && !a.Skipped
	}
	otherNonEmpty := strings.TrimSpace(a.Other) != ""
	if a.Other != "" && !otherNonEmpty {
		return false
	}
	return a.Note == "" && otherNonEmpty != a.Skipped
}

func EncodeQuestionResponse(answers []QuestionAnswer) map[string]any {
	if answers == nil {
		answers = []QuestionAnswer{}
	}
	return map[string]any{"answers": answers}
}

type Question = observation.Question
type QuestionRequest struct {
	ThreadID  string     `json:"threadId"`
	TurnID    string     `json:"turnId"`
	ItemID    string     `json:"itemId"`
	Questions []Question `json:"questions"`
}

func DecodeQuestionRequest(params jsontext.Value) (QuestionRequest, error) {
	var wire struct {
		ThreadID  string           `json:"threadId"`
		TurnID    string           `json:"turnId"`
		ItemID    string           `json:"itemId"`
		Questions []jsontext.Value `json:"questions"`
	}
	if err := json.Unmarshal(params, &wire); err != nil {
		return QuestionRequest{}, err
	}
	p := QuestionRequest{
		ThreadID: wire.ThreadID,
		TurnID:   wire.TurnID,
		ItemID:   wire.ItemID,
	}
	if wire.Questions != nil {
		p.Questions = make([]Question, len(wire.Questions))
		for i, raw := range wire.Questions {
			if err := p.Questions[i].UnmarshalJSON(raw); err != nil {
				return QuestionRequest{}, err
			}
		}
	}
	return p, nil
}

type ResolvedRequest struct {
	ThreadID  string         `json:"threadId"`
	RequestID jsontext.Value `json:"requestId"`
}

func DecodeResolvedRequest(params jsontext.Value) (ResolvedRequest, error) {
	var p ResolvedRequest
	err := json.Unmarshal(params, &p)
	return p, err
}
