package presentation

import (
	"fmt"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
)

// CompactEditEffects groups observed file effects by action within one
// invocation. A directory is already an exact structural effect, not a common
// ancestor guessed from file paths. Details keep the individual effects.
func CompactEditEffects(values []Value) []Value {
	type fileGroup struct {
		index int
		paths map[string]struct{}
	}
	var groups map[diffmodel.ReviewAction]fileGroup
	shown := make([]Value, 0, len(values))
	for _, value := range values {
		if value.EditAction == "" || value.EditDirectory {
			shown = append(shown, value)
			continue
		}
		group, ok := groups[value.EditAction]
		if !ok {
			if groups == nil {
				groups = make(map[diffmodel.ReviewAction]fileGroup)
			}
			groups[value.EditAction] = fileGroup{index: len(shown), paths: map[string]struct{}{value.Path: {}}}
			shown = append(shown, value)
			continue
		}
		group.paths[value.Path] = struct{}{}
	}
	for _, group := range groups {
		if count := len(group.paths); count > 1 {
			value := &shown[group.index]
			value.EditTarget = value.Path
			value.Path = ""
			value.Code, value.Fenced = "", false
			value.Label = EditFileCount(count)
		}
	}
	return shown
}

// EditFileCount names the distinct files in an observed edit group.
func EditFileCount(count int) string {
	if count == 1 {
		return "1 file"
	}
	return fmt.Sprintf("%d files", count)
}
