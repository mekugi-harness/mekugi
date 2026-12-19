package terminalview

import (
	"slices"
	"strings"
	"testing"
	"time"

	previewmodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/preview"
)

func TestPreviewLifecycleUsesPresentationTime(t *testing.T) {
	var pane PreviewPane
	now := time.Unix(100, 0)
	first := batchTestPreview("z", "/root", "first.go")
	first.Thread, first.Turn = "main", "turn"
	second := batchTestPreview("a", "/root/child", "second.go")
	second.Thread, second.Turn = "child", "turn"
	pane.Observe(first, now)
	pane.Observe(second, now)
	pane.Tick(now.Add(RevealDelay - time.Nanosecond))
	if len(pane.Order) != 0 {
		t.Fatal("preview revealed before presentation deadline")
	}
	pane.Tick(now.Add(RevealDelay))
	if !slices.Equal(pane.Order, []string{"z", "a"}) {
		t.Fatalf("same-instant admission lost order: %v", pane.Order)
	}
	batchTestRender(t, &pane, 31)
	first.Complete = true
	finished := now.Add(time.Second)
	pane.Observe(first, finished)
	pane.Observe(first, finished.Add(time.Second))
	pane.Resync(previewmodel.Scope{Workspaces: map[string]map[string]bool{"/workspace": {"main": true, "child": true}}}, []string{"a"})
	pane.Tick(finished.Add(CompletionHold - time.Nanosecond))
	if pane.Views["z"] == nil {
		t.Fatal("resync retired completion before its deadline")
	}
	pane.Tick(finished.Add(CompletionHold))
	if pane.Views["z"] != nil || pane.Views["a"] == nil {
		t.Fatal("duplicate completion extended deadline or retired running sibling")
	}
	pane.Observe(first, finished.Add(time.Hour))
	pane.Tick(finished.Add(2 * time.Hour))
	if pane.Views["z"] != nil {
		t.Fatal("restoration reopened expired completion")
	}
	pane.Resync(previewmodel.Scope{Workspaces: map[string]map[string]bool{"/workspace": {"main": true, "child": true}}}, []string{"a"})
	if pane.Views["a"] == nil {
		t.Fatal("Main retirement removed child")
	}
	pane.Resync(previewmodel.Scope{Workspaces: map[string]map[string]bool{"/workspace": {"main": true, "child": true}}}, nil)
	if pane.Tick(finished.Add(time.Hour)) || len(pane.Order) != 0 {
		t.Fatal("turn retirement retained preview work")
	}
}

func TestPreviewCompletionOnlyHoldsPaintedFiles(t *testing.T) {
	var pane PreviewPane
	now := time.Unix(100, 0)
	edit := batchTestPreview("call", "/root", "older.go", "newer.go")
	edit.PatchUpdate = true
	pane.Observe(edit, now)
	pane.Tick(now.Add(RevealDelay))
	if rows := strings.Join(batchTestRender(t, &pane, 16), "\n"); strings.Contains(rows, "older.go") || !strings.Contains(rows, "newer.go") {
		t.Fatalf("expected a single visible file:\n%s", rows)
	}
	edit.Complete = true
	pane.Observe(edit, now.Add(time.Second))
	if rows := strings.Join(batchTestRender(t, &pane, 31), "\n"); strings.Contains(rows, "older.go") || !strings.Contains(rows, "newer.go") || !strings.Contains(rows, "· preview") {
		t.Fatalf("resizing exposed a completion for an unseen file:\n%s", rows)
	}
}
