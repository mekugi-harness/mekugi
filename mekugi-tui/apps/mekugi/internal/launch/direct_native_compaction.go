package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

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
