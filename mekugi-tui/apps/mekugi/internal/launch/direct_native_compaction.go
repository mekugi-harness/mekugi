package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// directSourceValue describes the acquisition, not the model-visible source body.
func directSourceValue(reference, diagnostic string, success bool) activity.Value {
	verb := "Attached"
	if !success {
		verb = "Not attached"
		if diagnostic != "" {
			reference += " · " + diagnostic
		}
	}
	return activity.Value{Content: activityfeed.Content{Kind: "op", Verb: verb, Label: textsanitize.Safe(reference, false)}, Failed: !success}
}

func directSourceValues(raw jsontext.Value) []activity.Value {
	var sources []struct {
		Reference  string  `json:"reference"`
		Diagnostic *string `json:"diagnostic"`
	}
	if json.Unmarshal(raw, &sources) != nil {
		return nil
	}
	values := make([]activity.Value, 0, len(sources))
	for _, source := range sources {
		var diagnostic string
		if source.Diagnostic != nil {
			diagnostic = *source.Diagnostic
		}
		values = append(values, directSourceValue(source.Reference, diagnostic, source.Diagnostic == nil))
	}
	return values
}

func (c *directNativeConnection) projectCompactionLocked(rec *directItemRecord, fields map[string]jsontext.Value) {
	var reset bool
	_ = json.Unmarshal(fields["summaryFree"], &reset)
	var acquisition struct {
		Purpose string `json:"purpose"`
		Sources []struct {
			Reference  string `json:"reference"`
			Success    bool   `json:"success"`
			Diagnostic string `json:"diagnostic"`
		} `json:"sources"`
	}
	_ = json.Unmarshal(fields["sourceAcquisition"], &acquisition)
	reset = reset || acquisition.Purpose == "reload"

	details := &activity.ItemDetails{}
	if reset {
		details.CompactionMethod = observation.ContextReset
	}
	rec.entry.Text = decodeJSONString(fields["summary"])
	var receipts []activity.Value
	if rec.entry.ItemComplete {
		rec.entry.ContextBoundary = true
		delete(c.threadSkillReads, rec.threadID)
		started, ended := nativeItemTime(fields, "startedAtMs"), nativeItemTime(fields, "completedAtMs")
		if !started.IsZero() && !ended.Before(started) {
			details.CompactionElapsed, details.CompactionTimed = ended.Sub(started), true
		}
		if len(acquisition.Sources) > 0 {
			var sources []string
			for _, source := range acquisition.Sources {
				receipts = append(receipts, directSourceValue(source.Reference, source.Diagnostic, source.Success))
				disposition := "reloaded"
				if !source.Success {
					disposition = "not reloaded"
					if source.Diagnostic != "" {
						disposition += ": " + source.Diagnostic
					}
				}
				sources = append(sources, fmt.Sprintf("- %s: %s", source.Reference, disposition))
			}
			if rec.entry.Text != "" {
				rec.entry.Text += "\n\n"
			}
			rec.entry.Text += "Reloaded sources\n\n" + strings.Join(sources, "\n")
		}
	} else if reset {
		details.CompactionLabel = "Resetting context"
	} else {
		details.CompactionLabel = "Compacting context"
	}
	rec.entry.Values = (activity.ItemContent{Facts: rec.entry.Facts, Details: details}).Values()
	if len(receipts) > 0 {
		rec.entry.Values = append(rec.entry.Values, activity.Value{
			Content: activityfeed.Content{Kind: "attachments", Verb: "Attach"},
			Members: receipts,
		})
	}
	activity.Identify(rec.entry.Values, rec.seq)
}

func directResetDidNotComplete(status string) bool {
	return status == "failed" || status == "canceled"
}

func (c *directNativeConnection) projectResetOutcomeLocked(rec *directItemRecord, status, diagnostic string) {
	if !directResetDidNotComplete(status) {
		rec.entry.Suppressed = true
		return
	}
	for _, candidate := range c.items[rec.threadID] {
		if candidate.turnID == rec.turnID && candidate.itemType == "contextCompaction" && !candidate.entry.ItemComplete {
			candidate.entry.Live, candidate.entry.Running, candidate.entry.Suppressed = false, false, true
			candidate.entry.Revision++
		}
	}
	rec.entry.Live, rec.entry.Running, rec.entry.ItemComplete = false, false, true
	rec.entry.Outcome, rec.entry.Text = status, diagnostic
	if rec.entry.Completed.IsZero() {
		rec.entry.Completed = time.Now()
	}
	rec.entry.Values = (activity.ItemContent{
		Facts: rec.entry.Facts,
		Details: &activity.ItemDetails{
			CompactionLabel: "Context reset " + status, CompactionMethod: observation.ContextReset,
		},
	}).Values()
}
