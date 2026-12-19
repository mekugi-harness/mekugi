package terminalview

import (
	"cmp"
	"maps"
	"slices"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	previewmodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/preview"
)

const (
	CompletionHold = 1500 * time.Millisecond
	RevealDelay    = 300 * time.Millisecond
)

type pendingPreview struct {
	preview previewmodel.Preview
	since   time.Time
	order   uint64
}

// Observe receives cumulative snapshots. Completion can only settle files
// painted in the previous frame, even when a sibling has the dock open.
func (p *PreviewPane) Observe(preview previewmodel.Preview, now time.Time) {
	if preview.Complete {
		delete(p.pending, preview.ID)
		view := p.Views[preview.ID]
		if view == nil || view.Complete {
			return
		}
		var visible []diffmodel.ReviewFile
		for _, file := range preview.Files {
			key := previewFileKey{preview.ID, cmp.Or(file.AfterPath, file.BeforePath)}
			if slices.Contains(p.shown, key) {
				visible = append(visible, file)
			}
		}
		if len(visible) == 0 {
			p.withdraw(preview.ID)
			return
		}
		preview.Files = visible
	}
	if preview.Caller == "" && preview.Workspace != "" {
		preview.Caller = "/root"
	}
	if p.Views[preview.ID] == nil {
		if preview.Workspace == "" || preview.Status == "" && len(preview.Files) == 0 && preview.Input == "" {
			delete(p.pending, preview.ID)
			return
		}
		if p.pending == nil {
			p.pending = make(map[string]pendingPreview)
		}
		pending, exists := p.pending[preview.ID]
		if !exists {
			p.sequence++
			pending.since, pending.order = now, p.sequence
		}
		pending.preview = preview
		p.pending[preview.ID] = pending
		return
	}
	delete(p.pending, preview.ID)
	p.Update(preview, now)
}

func (p *PreviewPane) Tick(now time.Time) bool {
	for _, pending := range slices.SortedFunc(maps.Values(p.pending), func(a, b pendingPreview) int {
		if a.order < b.order {
			return -1
		}
		if a.order > b.order {
			return 1
		}
		return 0
	}) {
		if now.Sub(pending.since) >= RevealDelay {
			p.Update(pending.preview, now)
			delete(p.pending, pending.preview.ID)
		}
	}
	changed := p.ExpireBatches(now, CompletionHold)
	return changed || len(p.Order) > 0 || len(p.pending) > 0
}

func (p *PreviewPane) Resync(scope previewmodel.Scope, ids []string) {
	retained := func(preview previewmodel.Preview, complete bool) bool {
		return scope.Workspaces[preview.Workspace][preview.Thread] && (complete || slices.Contains(ids, preview.ID))
	}
	p.Order = slices.DeleteFunc(p.Order, func(id string) bool {
		view := p.Views[id]
		if retained(view.Current, view.Complete) {
			return false
		}
		delete(p.Views, id)
		return true
	})
	for id, pending := range p.pending {
		if !retained(pending.preview, false) {
			delete(p.pending, id)
		}
	}
}

// Hide ends any hold when a delivered frame has no Live Diff dock.
func (p *PreviewPane) Hide(now time.Time) {
	if p.shown != nil {
		p.shown = nil
		p.ExpireBatches(now, 0)
	}
}
