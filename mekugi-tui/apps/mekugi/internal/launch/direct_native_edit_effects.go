package launch

import (
	"fmt"
	"path/filepath"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type nativeEditReceipt struct {
	files    []nativeCapturedFile
	edits    []activity.Value
	external []activity.ChangeRow
}

func (file nativeCapturedFile) absolutePath() string {
	if filepath.IsAbs(file.path) {
		return filepath.Clean(file.path)
	}
	return filepath.Join(file.chunk.Workspace, file.path)
}

func (r *nativeEditReceipt) project() {
	externalPaths := make(map[string]struct{})
	var incompletePaths map[string]struct{}
	var externalIDs []string
	external := func(path, change string) {
		externalPaths[path] = struct{}{}
		if change != "" && !slices.Contains(externalIDs, change) {
			externalIDs = append(externalIDs, change)
		}
	}
	var values []activity.Value
	for _, file := range r.files {
		path, chunk := file.absolutePath(), file.chunk
		action := chunk.Review.Action()
		if !isWorkspaceScope(file.scope) {
			external(path, chunk.Change)
			continue
		}
		if chunk.Review.Incomplete != "" {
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
		label := fmt.Sprintf("%s +%d -%d", activity.SourceCode(name), file.added, file.removed)
		values = append(values, activity.Value{
			Effect: true, Exited: true, Path: path, EditTarget: path, EditAction: action,
			Content: activityfeed.Content{Kind: "op", Verb: action.Title(), Label: label},
		})
	}
	r.edits = activity.CompactEditEffects(values)
	if count := len(incompletePaths); count > 0 {
		r.edits = append(r.edits, activity.Value{
			Effect: true, Exited: true,
			Content: activityfeed.Content{Kind: "op", Verb: "Capture incomplete", Label: activity.EditFileCount(count)},
		})
	}
	if count := len(externalPaths); count > 0 {
		label := strings.Replace(activity.EditFileCount(count), "file", "external file", 1)
		note := ""
		if len(externalIDs) > 0 {
			note = "mchanges " + strings.Join(externalIDs, " ") + " --summary"
		}
		r.external = []activity.ChangeRow{{Verb: "Captured", Label: label, Note: note}}
	}
}
