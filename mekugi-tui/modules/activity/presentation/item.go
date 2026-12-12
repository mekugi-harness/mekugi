package presentation

import (
	"cmp"
	"fmt"
	"math"
	"slices"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

// ItemContent admits one original observation for source interpretation. It is
// transient input, not a second feed, and contains no renderer state or handles.
type ItemContent struct {
	Facts
	Details             *ItemDetails
	ReasoningParts      []string
	Message, Assignment *DirectedContent
	StartLabel          *string
	ErrorDetail         string
	SideQuestion        *SideQuestion
}

type DirectedContent struct{ From, To, Text string }

// SideQuestion retains an independent tool exchange without ordinary delivery.
type SideQuestion struct {
	From, To, Question, Answer string
	Answered                   bool
}

type ItemDetails struct {
	CompactionMethod                      observation.CompactionMethod `json:"-"`
	CompactionContext                     *observation.Context         `json:"-"`
	CompactionElapsed                     time.Duration                `json:"-"`
	CompactionLabel                       string
	CompactionTimed                       bool   `json:"-"`
	ToolDetail                            string `json:",omitempty"`
	CommandText, Status, Timeout, Workdir string
	ReasoningLive, WaitLive               bool
	Output                                int
	SearchResults                         *int
	Questions                             []Question
	Attachments                           []Value
	Wait                                  *Value
	Hook                                  *HookDetails
	Thought                               time.Duration
}

// Source: apps/mekugi/internal/router/live_activity_blocks.go:35:175@35fd8de4.
func (entry ItemContent) Values() (blocks []Value) {
	defer func() {
		defer func() { Identify(blocks, entry.Seq) }()
		if n := entry.Details; n != nil && n.Timeout != "" {
			for i := range blocks {
				if !slices.Contains(blocks[i].Timeouts, n.Timeout) {
					blocks[i].Timeouts = append(slices.Clone(blocks[i].Timeouts), n.Timeout)
				}
			}
		}
		if entry.Details != nil && len(blocks) > 0 {
			blocks[0].DetailCode = textsanitize.Safe(entry.Details.ToolDetail, false)
		}
		if entry.Kind == "tool" && entry.Details != nil && entry.Details.Workdir != "" && len(blocks) > 0 {
			// Every row keeps the directory for merging; one label per invocation.
			for i := range blocks {
				blocks[i].Workdir = textsanitize.Safe(entry.Details.Workdir, false)
			}
			blocks[0].ShowWorkdir = true
		}
	}()
	text := textsanitize.Safe(entry.Text, false)
	source := textsanitize.MarkdownSource(entry.Text)
	switch entry.Kind {
	case "hook":
		n := entry.Details
		if n == nil || n.Hook == nil {
			return nil
		}
		return []Value{{Kind: "op", Verb: "Run", Hook: new(*n.Hook), Label: text, Output: n.Output}}
	case "reply":
		// Direction comes from the delivered message, never from its text.
		if entry.Message != nil {
			summary, details := entry.replySections(entry.Message.Text)
			return []Value{{Kind: "message", From: entry.Message.From, To: entry.Message.To, Owner: entry.Agent, Body: textsanitize.MarkdownSource(entry.Message.Text), ReplySummary: summary, ReplyDetails: details}}
		}
	case "question":
		label, body, _ := strings.Cut(text, "\n")
		block := Value{Kind: "op", Verb: "Asked", Label: label, Body: body}
		if entry.Details != nil {
			block.Questions = slices.Clone(entry.Details.Questions)
			block.SourceOmitted = slices.ContainsFunc(block.Questions, func(q Question) bool { return strings.TrimSpace(q.Options) != "" })
		}
		return []Value{block}
	case "attachments":
		if entry.Details != nil {
			return CloneValues(entry.Details.Attachments)
		}
	case "progress":
		if q := entry.SideQuestion; q != nil {
			blocks = []Value{{Kind: "progress", From: q.From, Body: text, Live: entry.Details != nil && entry.Details.WaitLive},
				{Kind: "message", From: q.From, To: q.To, Body: textsanitize.MarkdownSource(q.Question)}}
			if q.Answered {
				summary, details := entry.replySections(q.Answer)
				blocks = append(blocks, Value{Kind: "message", From: q.To, To: q.From, Body: textsanitize.MarkdownSource(q.Answer), ReplySummary: summary, ReplyDetails: details})
			}
			return blocks
		}
		if entry.Details != nil && entry.Details.Wait != nil {
			block := *entry.Details.Wait
			block.Live = entry.Details.WaitLive
			return []Value{block}
		}
		return []Value{{Kind: "progress", Body: text}}
	case "assignment":
		if entry.Assignment != nil {
			return []Value{{Kind: "message", From: entry.Assignment.From, To: entry.Assignment.To, Owner: entry.Agent, Body: textsanitize.Safe(entry.Assignment.Text, false)}}
		}
	case "reasoning":
		if len(entry.ReasoningParts) == 0 {
			blocks = ReasoningSections(source)
		} else {
			for _, part := range entry.ReasoningParts {
				part = textsanitize.MarkdownSource(part)
				if ReasoningSummaryBody(part) != "" {
					blocks = append(blocks, ReasoningSections(part)...)
				}
			}
		}
		for i := range blocks {
			blocks[i].Section = i
		}
		if entry.Details != nil && len(blocks) > 0 {
			last := &blocks[len(blocks)-1]
			last.Live = entry.Details.ReasoningLive
			// Duration belongs to the item, not to each detected section.
			last.Thought = entry.Details.Thought
		}
		return blocks
	case "command":
		if entry.Details != nil {
			return []Value{{Kind: "op", Verb: "Run", Label: textsanitize.Safe(entry.Details.Status, false), Code: textsanitize.Safe(entry.Details.CommandText, false), Lang: "bash", Fenced: true}}
		}
	case "final":
		summary, details := entry.replySections(entry.Text)
		block := Value{Kind: "final", Body: source, Owner: entry.Agent, ReplySummary: summary, ReplyDetails: details}
		if entry.Message != nil {
			block.From, block.To = entry.Message.From, entry.Message.To
		}
		return []Value{block}
	case "start":
		if entry.StartLabel != nil {
			block := Value{Kind: "start", Label: textsanitize.Safe(*entry.StartLabel, false)}
			if entry.Assignment != nil {
				block.From, block.To = entry.Assignment.From, entry.Assignment.To
				block.Body = textsanitize.Safe(entry.Assignment.Text, false)
			}
			return []Value{block}
		}
	case "error":
		if entry.ErrorDetail != "" {
			text = textsanitize.Safe(entry.ErrorDetail, false)
		}
		return []Value{{Kind: "error", Body: text, Label: entry.Agent, Owner: entry.Agent}}
	case "compaction":
		label := "Context compacted"
		var method observation.CompactionMethod
		if n := entry.Details; n != nil {
			method = n.CompactionMethod
			if method == observation.ContextReset {
				label = "Context reset"
			}
			label = cmp.Or(n.CompactionLabel, label)
			if c := n.CompactionContext; c != nil && c.Known {
				if c.Window > 0 {
					percent := math.Round(100 * float64(c.Tokens) / float64(c.Window))
					label += fmt.Sprintf(" at %.0f%% (%d tokens)", percent, c.Tokens)
				} else {
					label += fmt.Sprintf(" at %d tokens", c.Tokens)
				}
			}
			if n.CompactionTimed {
				label += " • " + FormatDuration(n.CompactionElapsed)
			}
		}
		return []Value{{Kind: "compaction", Label: label, Body: source, CompactionMethod: method}}
	case "tool":
		blocks := FoldStages(Operations(text))
		if len(blocks) == 1 && slices.Contains([]string{"Search", "Web Search", "List", "Inspect"}, blocks[0].Verb) && entry.Details != nil {
			if entry.Details.SearchResults != nil {
				blocks[0].Results = new(*entry.Details.SearchResults)
			}
		}
		if entry.Details != nil && len(blocks) > 0 {
			blocks[len(blocks)-1].Output = entry.Details.Output
		}
		if n := entry.Details; n != nil && n.Status == "failed" {
			// A failed tool call states its outcome as a failure, not a label.
			for i := range blocks {
				if blocks[i].Verb == "MCP" {
					blocks[i].Failed, blocks[i].Label = true, strings.TrimSuffix(blocks[i].Label, " · failed")
				}
			}
		}
		return GroupOperations(blocks)
	}
	return []Value{{Kind: "text", Body: source}}
}
