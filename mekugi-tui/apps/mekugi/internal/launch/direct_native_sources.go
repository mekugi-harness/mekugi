package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strings"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type directSource struct {
	Reference  string  `json:"reference"`
	Diagnostic *string `json:"diagnostic"`
	Success    *bool   `json:"success"`
	Kind       string  `json:"kind"`
	Content    struct {
		Type  string  `json:"type"`
		Text  *string `json:"text"`
		Bytes *int    `json:"bytes"`
		Part  *int    `json:"part"`
		Start *int    `json:"start"`
		End   *int    `json:"end"`
	} `json:"content"`
}

func (s directSource) attached() bool {
	return s.Diagnostic == nil && (s.Success == nil || *s.Success)
}

type directSourcePart struct {
	Type     string  `json:"type"`
	Text     *string `json:"text"`
	ImageURL string  `json:"image_url"`
	Detail   string  `json:"detail"`
}

type directSourceDetail struct {
	text, image string
}

func (rec *directItemRecord) projectSources(fields map[string]jsontext.Value) []activity.Value {
	var sources []directSource
	if json.Unmarshal(fields["sourceReceipts"], &sources) != nil {
		sources = nil
	}
	if rec.entry.Kind != "attachments" {
		return rec.sourceValues(sources, nil, len(rec.entry.Values))
	}
	if len(sources) == 0 {
		sources = []directSource{{Reference: "Content unavailable", Success: new(false)}}
		return rec.sourceValues(sources, nil, 0)
	}
	return rec.sourceValues(sources, fields["output"], 0)
}

// The record owns the snapshots. Receipt indices distinguish repeated names
// and stay stable when completion changes the row revision.
func (rec *directItemRecord) sourceValues(sources []directSource, output jsontext.Value, offset int) []activity.Value {
	rec.sourceDetails = nil
	if len(sources) == 0 {
		return nil
	}
	var parts []directSourcePart
	var text *string
	switch output.Kind() {
	case '"':
		text = new(decodeJSONString(output))
	case '[':
		if json.Unmarshal(output, &parts) != nil {
			parts = nil
		}
	}
	rec.sourceDetails = make(map[string]directSourceDetail, len(sources))
	values := make([]activity.Value, len(sources))
	for i, source := range sources {
		verb, label := "Attached", source.Reference
		if !source.attached() {
			verb = "Not attached"
			if source.Diagnostic != nil && *source.Diagnostic != "" {
				label += " · " + *source.Diagnostic
			}
		}
		operation := offset + i + 1
		values[i] = activity.Value{
			Content: activityfeed.Content{Kind: "op", Verb: verb, Label: textsanitize.Safe(label, false)},
			Source:  rec.seq, Operation: operation, SourceOmitted: true, Failed: !source.attached(),
			AttachmentKind: source.Kind, AttachmentID: fmt.Sprintf("%s/%d", rec.id, i),
		}
		rec.sourceDetails[values[i].AttachmentID] = source.resolve(text, parts)
	}
	return values
}

func (s directSource) resolve(output *string, parts []directSourcePart) directSourceDetail {
	unavailable := directSourceDetail{text: "Attachment content unavailable."}
	if !s.attached() {
		return unavailable
	}
	c := s.Content
	var part directSourcePart
	if c.Part != nil {
		if *c.Part < 0 || *c.Part >= len(parts) {
			return unavailable
		}
		part = parts[*c.Part]
	}
	var text string
	var size int
	switch c.Type {
	case "output":
		if c.Part != nil {
			if part.Type != "input_text" {
				return unavailable
			}
			output = part.Text
		}
		if output == nil || c.Start == nil || c.End == nil || *c.Start < 0 || *c.End < *c.Start || *c.End > len(*output) {
			return unavailable
		}
		text = (*output)[*c.Start:*c.End]
		if !utf8.ValidString(text) {
			return unavailable
		}
		size = len(text)
	case "preview":
		if c.Text == nil || c.Bytes == nil {
			return unavailable
		}
		text, size = *c.Text, *c.Bytes
		if size < len(text) || size > 0 && text == "" {
			return unavailable
		}
	case "image":
		if part.Type != "input_image" {
			return unavailable
		}
		header, encoded, ok := strings.Cut(part.ImageURL, ",")
		if !ok || encoded == "" || len(encoded) > (terminalui.ImageInputLimit+2)/3*4 {
			return unavailable
		}
		switch header {
		case "data:image/png;base64", "data:image/jpeg;base64", "data:image/gif;base64", "data:image/webp;base64":
			label := strings.TrimSuffix(strings.TrimPrefix(header, "data:"), ";base64")
			if part.Detail != "" {
				label += " · " + part.Detail
			}
			return directSourceDetail{text: label, image: encoded}
		default:
			return unavailable
		}
	default:
		return unavailable
	}
	if size == 0 {
		return directSourceDetail{text: "Empty attachment (0 bytes)."}
	}
	// Bound the text retained by the terminal, without pinning a large envelope.
	if len(text) > 1<<20 {
		end := 1 << 20
		for !utf8.RuneStart(text[end]) {
			end--
		}
		text = text[:end]
	}
	if size > len(text) {
		text += fmt.Sprintf("\n[Preview · %d of %d bytes]", len(text), size)
	} else if output != nil && len(*output) > 1<<20 {
		text = strings.Clone(text)
	}
	return directSourceDetail{text: text}
}
