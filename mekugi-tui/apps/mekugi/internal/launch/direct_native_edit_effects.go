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

type directPathEffect struct {
	ChangeID     string                 `json:"changeId"`
	AbsolutePath string                 `json:"absolutePath"`
	Scope        string                 `json:"scope"`
	Kind         string                 `json:"kind"`
	Action       diffmodel.ReviewAction `json:"action"`
	FileCount    *int                   `json:"fileCount"`
}

func (p directPathEffect) valid() bool {
	return filepath.IsAbs(p.AbsolutePath) && (p.Kind == "file" || p.Kind == "directory") &&
		(p.Action == diffmodel.ReviewAdd || p.Action == diffmodel.ReviewDelete)
}

type nativeCapturedPath struct {
	directPathEffect
	workspace, source string
}

func (p nativeCapturedPath) value() activity.Value {
	label := activity.SourceCode(pathdisplay.ForWorkspace(p.workspace, p.AbsolutePath))
	if p.Kind == "directory" {
		count := "file count unavailable"
		if p.FileCount != nil {
			count = activity.EditFileCount(*p.FileCount)
		}
		label += " • " + count
	}
	return activity.Value{
		Effect: true, Exited: true, Path: p.AbsolutePath, EditTarget: p.AbsolutePath,
		EditAction: p.Action, EditDirectory: p.Kind == "directory",
		Content: activityfeed.Content{Kind: "op", Verb: p.Action.Title(), Label: label},
	}
}

type nativeEditReceipt struct {
	files    []nativeCapturedFile
	paths    []nativeCapturedPath
	edits    []activity.Value
	external []activity.ChangeRow
}

func (file nativeCapturedFile) absolutePath() string {
	if filepath.IsAbs(file.path) {
		return filepath.Clean(file.path)
	}
	return filepath.Join(file.chunk.Workspace, file.path)
}

// project retains complete file evidence and typed path effects. Directory
// effects cover only matching descendants in the same capture; an unrelated
// read/diff or a similarly spelled path cannot establish a directory effect.
func (r *nativeEditReceipt) project() {
	type endpoint struct {
		change, path string
		action       diffmodel.ReviewAction
	}
	directories := make(map[endpoint]struct{})
	for _, p := range r.paths {
		if p.Kind == "directory" && isWorkspaceScope(p.Scope) {
			directories[endpoint{p.ChangeID, filepath.Clean(p.AbsolutePath), p.Action}] = struct{}{}
		}
	}
	covered := func(e endpoint) bool {
		if len(directories) == 0 {
			return false
		}
		for {
			parent := filepath.Dir(e.path)
			if parent == e.path {
				return false
			}
			e.path = parent
			if _, ok := directories[e]; ok {
				return true
			}
		}
	}
	textEndpoints := make(map[endpoint]struct{}, len(r.files))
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
		e := endpoint{chunk.Change, path, action}
		if !isWorkspaceScope(file.scope) {
			textEndpoints[e] = struct{}{}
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
		textEndpoints[e] = struct{}{}
		if covered(e) {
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
	paths := r.paths[:0]
	for _, p := range r.paths {
		path := filepath.Clean(p.AbsolutePath)
		e := endpoint{p.ChangeID, path, p.Action}
		if _, inText := textEndpoints[e]; p.Kind == "file" && inText {
			continue
		}
		paths = append(paths, p)
		if !isWorkspaceScope(p.Scope) {
			if p.Kind == "file" {
				external(path, p.ChangeID)
			}
			continue
		}
		if !covered(e) {
			values = append(values, p.value())
		}
	}
	r.paths = paths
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
