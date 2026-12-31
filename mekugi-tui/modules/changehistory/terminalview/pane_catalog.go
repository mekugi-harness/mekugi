package terminalview

import (
	"context"
	"errors"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

// Render only the file sections that can intersect the viewport, plus one
// preceding section so scrolling up can cross a file boundary. Starts remain
// indexed by catalog position for the existing navigator and selection model.
func (c *Pane) renderWindow(ctx context.Context, files []presentation.File, width, height int) (Render, error) {
	start, end := c.view.Selected, c.view.Selected
	for start > 0 {
		start--
		if len(files[start].Chunks) > 0 {
			break
		}
	}
	for remaining := height + 1; end < len(files) && remaining > 0; end++ {
		if len(files[end].Chunks) > 0 {
			remaining--
		}
	}
	if c.isolatedKey != "" && c.isolatedKey != files[c.view.Selected].Key() {
		c.isolatedKey = ""
	}
	var r Render
	for {
		var err error
		r, err = c.renderer.renderFiles(ctx, c.theme, files[start:end], c.workspace, width, c.visibleBefore[start], c.visibleFiles, c.isCollapsed)
		if err == nil {
			break
		}
		var failure *sectionError
		if ctx.Err() != nil || !errors.As(err, &failure) {
			return Render{}, err
		}
		index := start + failure.index
		if index < start || index >= end {
			return Render{}, err
		}
		if c.isolatedKey == "" && len(c.loaded) > 1 {
			// Width-dependent wrapping can take several individually valid
			// patches over the shared limit. Keep the selected one paintable.
			c.isolatedKey = files[c.view.Selected].Key()
			for i := start; i < end; i++ {
				if i != c.view.Selected {
					key := files[i].Key()
					delete(c.loaded, key)
					files[i] = c.view.Visible[key]
				}
			}
			c.refreshFileStats()
			continue
		}
		key := files[index].Key()
		if _, loaded := c.loaded[key]; !loaded || len(files[index].Chunks) == 0 || files[index].Chunks[0].Review.Incomplete != "" {
			return Render{}, err
		}
		f := unavailablePatch(files[index], err)
		c.loaded[key], files[index] = f, f
		c.refreshFileStats()
	}
	starts := make([]int, len(files))
	copy(starts[start:end], r.Starts)
	for i := end; i < len(files); i++ {
		starts[i] = len(r.Lines)
	}
	r.Starts, r.Counts = starts, c.fileCounts
	return r, nil
}

// PatchDemand returns the first unloaded file actually visible in the last
// painted viewport. The client serializes demands in its acquisition lane.
func (c *Pane) PatchDemand(thread string) *presentation.FileRequest {
	if !c.catalog || c.failure != "" {
		return nil
	}
	for i := c.view.Selected; i < len(c.files) && i < len(c.rendering.Starts); i++ {
		if c.rendering.Starts[i] >= min(len(c.rendering.Lines), c.offset+c.rows) {
			break
		}
		file := c.files[i]
		if c.isCollapsed(file) {
			continue
		}
		if c.isolatedKey != "" && file.Key() != c.isolatedKey {
			continue
		}
		if len(file.Chunks) == 0 || !file.Chunks[0].Deferred {
			continue
		}
		if _, ok := c.loaded[file.Key()]; ok {
			continue
		}
		return &presentation.FileRequest{Thread: thread, Turn: c.turn, Key: file.Key(), Caller: c.view.Caller, Revision: c.publicationRevision}
	}
	if c.navigation.ChangesTab || (c.navigation.Width(c.lastWidth) == 0 && c.stack == 0 && !c.navigation.Focused) {
		return nil
	}
	n := &c.navigation
	for _, entry := range n.Entries[n.Top:min(len(n.Entries), n.Top+max(0, c.navRows-2))] {
		if entry.File < 0 {
			continue
		}
		file := c.files[entry.File]
		if file.Status.Directory || c.fileCounts[entry.File].Added >= 0 {
			continue
		}
		if _, known := c.catalogCounts[file.Key()]; !known {
			return &presentation.FileRequest{Thread: thread, Turn: c.turn, Key: file.Key(), Caller: c.view.Caller, Revision: c.publicationRevision, CountsOnly: true}
		}
	}
	return nil
}

// ApplyPatch admits only the catalog revision that requested the patch.
// Compose the exact capture chain through the same caller-baseline reducer
// as eager publications; retain patches only for files in the viewport.
func (c *Pane) ApplyPatch(req presentation.FileRequest, patch presentation.FilePatch, err error) {
	if c.publicationRevision != req.Revision || req.Caller != c.view.Caller || req.Turn != c.turn || !c.catalog {
		return
	}
	if c.catalogCounts == nil {
		c.catalogCounts = make(map[string]diffmodel.Counts)
	}
	if req.CountsOnly {
		count := diffmodel.Counts{Added: -1, Removed: -1}
		if patch.Counts != nil {
			count = *patch.Counts
		}
		c.catalogCounts[req.Key] = count
		c.refreshFileStats()
		c.dirty = true
		return
	}
	if c.loaded == nil {
		c.loaded = make(map[string]presentation.File)
	}
	for i, file := range c.view.Files {
		if i < len(c.rendering.Starts) && (i < c.view.Selected || c.rendering.Starts[i] >= c.offset+c.rows) {
			delete(c.loaded, file.Key())
		}
	}
	idx := -1
	for i := c.view.Selected; i < len(c.files) && i < len(c.rendering.Starts) && c.rendering.Starts[i] < min(len(c.rendering.Lines), c.offset+c.rows); i++ {
		if c.files[i].Key() == req.Key {
			idx = i
			break
		}
	}
	if idx < 0 {
		c.refreshChanges()
		return
	}
	file := c.view.Files[idx]
	if err != nil || patch.Composed == nil && patch.Net == nil && len(patch.Captures) == 0 {
		file = unavailablePatch(file, err)
	} else {
		file = patch.Resolve(file, c.view.Visible[req.Key], req.Caller)
	}
	c.catalogCounts[req.Key] = file.NetCounts()
	c.loaded[req.Key] = file
	c.refreshChanges()
}

func unavailablePatch(file presentation.File, err error) presentation.File {
	text := "Saved patch unavailable"
	if err != nil {
		text += ": " + strings.TrimSpace(err.Error())
	}
	return file.WithNetChunk(presentation.Chunk{Status: text, Review: diffmodel.ReviewFile{BeforePath: file.Path, AfterPath: file.Path, Incomplete: text}})
}
