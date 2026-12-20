// Package observation contains decoded, read-only session facts. These values
// carry no backend request IDs, process handles, or execution capabilities.
package observation

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
)

type Context struct {
	Tokens, Window uint64
	Known          bool
}

// CompactionMethod is supplied by the initiating runtime, never inferred from
// summary text. The zero value preserves historical summary presentation.
type CompactionMethod string

const (
	ContextReset CompactionMethod = "reset"
)

type Question struct {
	ID       string           `json:"id"`
	Header   string           `json:"header"`
	Question string           `json:"question"`
	IsSecret bool             `json:"isSecret"`
	Options  []QuestionOption `json:"options"`
}

func (q *Question) UnmarshalJSON(data []byte) error {
	var stored struct {
		ID       string           `json:"id"`
		Header   string           `json:"header"`
		Question string           `json:"question"`
		Title    string           `json:"title"`
		IsSecret bool             `json:"isSecret"`
		Options  []jsontext.Value `json:"options"`
	}
	if err := json.Unmarshal(data, &stored, json.MatchCaseInsensitiveNames(true)); err != nil {
		return err
	}
	decoded := Question{ID: stored.ID, Header: stored.Header, Question: stored.Question, IsSecret: stored.IsSecret}
	if decoded.Question == "" {
		decoded.Question = stored.Title
	}
	if stored.Options != nil {
		decoded.Options = make([]QuestionOption, 0, len(stored.Options))
	}
	for _, value := range stored.Options {
		var option QuestionOption
		if value.Kind() == '"' {
			if err := json.Unmarshal(value, &option.Label); err != nil {
				return err
			}
		} else if err := json.Unmarshal(value, &option); err != nil {
			return err
		}
		decoded.Options = append(decoded.Options, option)
	}
	*q = decoded
	return nil
}

type QuestionOptionPreview struct {
	Kind   string `json:"kind"`
	Text   string `json:"text,omitzero"`
	Figure string `json:"figure,omitzero"`
}

type QuestionOption struct {
	Label       string                `json:"label"`
	Description string                `json:"description,omitzero"`
	Preview     QuestionOptionPreview `json:"preview,omitzero"`
	Recommended bool                  `json:"recommended,omitzero"`
}
