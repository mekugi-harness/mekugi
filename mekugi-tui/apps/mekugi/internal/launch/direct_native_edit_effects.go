package launch

import (
	"fmt"
	"path/filepath"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type nativeEditReceipt struct {
	files []nativeCapturedFile
	edits []activity.Value
}

func (file nativeCapturedFile) absolutePath() string {
	if filepath.IsAbs(file.path) {
		return filepath.Clean(file.path)
	}
	return filepath.Join(file.chunk.Workspace, file.path)
}

func (r *nativeEditReceipt) project() {
	var incompletePaths map[string]struct{}
	r.edits = nil
	for _, file := range r.files {
		path, chunk := file.absolutePath(), file.chunk
		action := chunk.Review.Action()
		verb := action.Title()
		if chunk.Review.Incomplete != "" && file.uiSpec == nil {
			if incompletePaths == nil {
				incompletePaths = make(map[string]struct{})
			}
			incompletePaths[path] = struct{}{}
			continue
		}
		name := pathdisplay.ForWorkspace(chunk.Workspace, path)
		if action == diffmodel.ReviewMove {
			name = pathdisplay.ForWorkspace(chunk.Workspace, chunk.Review.BeforePath) + " => " + name
		}
		label, outcome := activity.SourceCode(name), ""
		if chunk.Review.Incomplete != "" {
			outcome, action = "capture incomplete", ""
		} else if file.added >= 0 && file.removed >= 0 {
			label += fmt.Sprintf(" +%d -%d", file.added, file.removed)
		}
		r.edits = append(r.edits, activity.Value{
			Effect: true, Exited: true, Path: path, EditTarget: path, EditAction: action,
			GitCaptureID: file.gitCaptureID,
			EditOutcome:  outcome,
			UISpec:       file.uiSpec,
			Content:      activityfeed.Content{Kind: "op", Verb: verb, Label: label},
		})
	}
	if count := len(incompletePaths); count > 0 {
		r.edits = append(r.edits, activity.Value{
			Effect: true, Exited: true,
			Content: activityfeed.Content{Kind: "op", Verb: "Capture incomplete", Label: activity.EditFileCount(count)},
		})
	}
}
