package terminalview

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

type prCheckItem struct {
	Label  string `json:"label"`
	State  string `json:"state"`
	Detail string `json:"detail,omitempty"`
}

func prFigure(t *testing.T, state, review string, unresolved int, checks []prCheckItem) *figureview.Figure {
	t.Helper()
	const title = "Keep retries within the request deadline"
	data := map[string]any{"type": "pr", "version": 2, "title": title, "number": 42, "state": state, "repo": "orbit/client", "url": "https://github.com/orbit/client/pull/42", "head": "fix/deadline", "base": "main", "author": "sam", "commit": "ab12cde", "observedAt": 1767225600, "changes": map[string]int{"files": 2, "additions": 16, "deletions": 0, "commits": 1}, "unresolved": unresolved}
	if review != "" {
		data["review"] = review
	}
	if checks != nil {
		counts := map[string]int{"total": len(checks)}
		for _, state := range []string{"failed", "blocked", "running", "pending", "cancelled", "unknown", "skipped", "passed"} {
			counts[state] = 0
		}
		for _, item := range checks {
			counts[item.State]++
		}
		data["checks"] = checks
		data["checkCounts"] = counts
	}
	raw, err := json.Marshal(&data)
	if err != nil {
		t.Fatal(err)
	}
	return &figureview.Figure{Heading: title, Kind: "pr", Frozen: string(raw), Fallback: "invalid PR snapshot"}
}

func TestUISnapshotNativeFigurePR(t *testing.T) {
	passed := []prCheckItem{{Label: "Build", State: "passed"}, {Label: "Tests", State: "passed"}}
	for name, f := range map[string]*figureview.Figure{
		"open":            prFigure(t, "open", "approved", 0, passed),
		"draft":           prFigure(t, "draft", "", 0, []prCheckItem{}),
		"failed":          prFigure(t, "open", "changes_requested", 0, []prCheckItem{passed[0], {Label: "Tests", State: "failed", Detail: "Deadline exceeded"}, {Label: "Release", State: "blocked"}}),
		"review-required": prFigure(t, "open", "required", 0, passed),
		"unresolved":      prFigure(t, "open", "approved", 2, passed),
		"merged":          prFigure(t, "merged", "approved", 0, passed),
		"unknown":         prFigure(t, "closed", "", 0, nil),
	} {
		v := NewView()
		v.Conversation = true
		v.Update(&presentation.Publication{Entries: []presentation.Entry{{Seq: 1, Agent: "Main", Kind: "tool", Values: []presentation.Value{{Kind: "figure", Body: f.Heading, Figure: f}}}}}, Display{})
		frame := v.RenderConversation(76)
		uisnapshot.Assert(t, "testdata/snapshots/native-figure-pr-"+name+".txt", strings.Join(frame.Lines, "\n")+"\n")
	}
}
