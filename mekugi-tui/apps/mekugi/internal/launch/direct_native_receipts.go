package launch

import (
	"cmp"
	"context"
	"errors"
	"path/filepath"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// The server publishes task edits as separate file items. A non-overlapping
// shell capture uses the originating command ID after this prefix.
const taskLedgerPrefix = "task-ledger:"

// Receipt requests collect completed command items regardless of whether Saved
// Diff is open or readable. Hydration can enqueue an entire turn at once.
func (c *directNativeConnection) queueReceiptLocked(key nativeEditItem) {
	if c.receiptPending == nil {
		return
	}
	if c.receiptQueue == nil {
		c.receiptQueue = make(map[nativeEditItem]struct{})
	}
	c.receiptQueue[key] = struct{}{}
	select {
	case c.receiptPending <- struct{}{}:
	default:
	}
}

func (c *directNativeConnection) receiptLoop() {
	for {
		select {
		case <-c.ctx.Done():
			return
		case <-c.receiptPending:
		}
		c.mu.Lock()
		queued := c.receiptQueue
		c.receiptQueue = nil
		c.mu.Unlock()
		threads := make(map[string][]nativeEditItem)
		for key := range queued {
			threads[key.thread] = append(threads[key.thread], key)
		}
		for thread, keys := range threads {
			for batch := range slices.Chunk(keys, 100) {
				_ = c.loadReceipts(c.ctx, thread, batch)
			}
		}
	}
}

func (c *directNativeConnection) loadReceipts(ctx context.Context, thread string, keys []nativeEditItem) error {
	ids := make([]string, 0, len(keys))
	for _, key := range keys {
		ids = append(ids, key.item)
	}
	response, err := c.readChangePages(ctx, map[string]any{
		"threadId": thread, "receiptItemIds": ids, "includeExternal": true, "includeEphemeral": true, "limit": 100,
	})
	if err != nil {
		// Never publish a partial page as a complete set of edit receipts.
		response = directThreadChangesResponse{}
	}
	origins := make(map[string]directChangeOrigin, len(response.Changes))
	for _, origin := range response.Changes {
		origins[origin.ChangeID] = origin
	}
	c.mu.Lock()
	workspace, caller := c.workspaceForThreadLocked(thread), c.threadCallers[thread]
	c.mu.Unlock()
	receipts := make(map[nativeEditItem]nativeEditReceipt)
	for _, file := range response.Files {
		if len(file.ChangeIDs) != 1 {
			continue
		}
		origin := origins[file.ChangeIDs[0]]
		if origin.ThreadID != thread || origin.ItemID == "" {
			continue
		}
		key := nativeEditItem{thread, origin.TurnID, origin.ItemID}
		captured := capturedFileFor(file, origin, cmp.Or(response.Workspace, workspace), caller)
		captured.uiSpec = binding.DecodeUISpec(file.UISpec)
		if origin.SourceKind == "GitShell" {
			captured.gitCaptureID = origin.ChangeID
		}
		receipt := receipts[key]
		receipt.files = append(receipt.files, captured)
		receipts[key] = receipt
	}
	for key, receipt := range receipts {
		slices.SortStableFunc(receipt.files, func(a, b nativeCapturedFile) int {
			return cmp.Compare(a.chunk.CaptureOrder, b.chunk.CaptureOrder)
		})
		receipt.project()
		receipts[key] = receipt
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return err
	}
	if c.editReceipts == nil {
		c.editReceipts = make(map[nativeEditItem]nativeEditReceipt)
	}
	changed := false
	for _, key := range keys {
		rec := c.itemsByID[directItemKey{thread, key.item}]
		if rec == nil || rec.turnID != key.turn {
			continue
		}
		receipt := receipts[key]
		task := strings.HasPrefix(key.item, taskLedgerPrefix)
		if err != nil {
			// Keep read failure distinct from expiration. Don't replace a
			// known receipt or cache the failure across rehydration.
			if _, known := c.editReceipts[key]; known || !task {
				continue
			}
			rec.receiptUnavailable = true
		} else {
			c.editReceipts[key] = receipt
		}
		if len(receipt.files) != 0 || task || c.itemsByID[directItemKey{thread, taskLedgerPrefix + key.item}] != nil {
			rec.entry.Revision++
			changed = true
		}
	}
	if changed {
		c.publishLocked()
	}
	return err
}

func taskHistoryNotice(unavailable bool) activity.Value {
	message := "Task history expired"
	if unavailable {
		message = "Task history unavailable"
	}
	return activity.Value{Content: activityfeed.Content{Kind: "op", Verb: message}, Failed: true, Exited: true}
}

// readDetailPatch resolves only this command's capture at the selected path,
// never a net diff subsequently produced by another command.
func (c *directNativeConnection) readDetailPatch(ctx context.Context, key nativeEditItem, change, path string) (string, error) {
	resp, err := c.readChangePages(ctx, map[string]any{
		"threadId": key.thread, "itemId": key.item, "paths": []string{path},
		"perCapture": true, "includeExternal": true, "includeEphemeral": true, "limit": 100,
	})
	if err != nil {
		return "", err
	}
	for _, origin := range resp.Changes {
		if origin.ThreadID != key.thread || origin.TurnID != key.turn || origin.ItemID != key.item || origin.ChangeID != change {
			continue
		}
		for _, file := range resp.Files {
			if !slices.Equal(file.ChangeIDs, []string{change}) {
				continue
			}
			abs := cmp.Or(file.AbsolutePath, filepath.Join(origin.Workspace, file.Path))
			if abs == path {
				return file.UnifiedDiff, nil
			}
		}
	}
	return "", errors.New("the selected capture is no longer available")
}
