package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	changeui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/terminalview"
)

func TestDirectNativeIssue118CommandTargetNavigationAndSavedDiff(t *testing.T) {
	ws := t.TempDir()
	mustWrite := func(rel, body string) string {
		t.Helper()
		full := filepath.Join(ws, rel)
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
		return full
	}

	onePath := mustWrite("src/one.go", "package src\n// line 2 current\n// line 3 current\n// line 4\n")
	spacePath := mustWrite("src/my file.go", "l1\nl2\nl3\nl4\nl5\nl6\n")
	subRelPath := mustWrite("pkg/sub/rel.go", "sub1\nsub2\nsub3\n")
	fixturesPath := mustWrite("src/fixtures", "extensionless file\n")
	if err := os.MkdirAll(filepath.Join(ws, "pkg/sub/logs.v2"), 0o755); err != nil {
		t.Fatal(err)
	}

	socket := filepath.Join(shortTempDir(t), "native-118.sock")
	server := startMockNativeAppServer(t, socket)
	changesPayload, err := json.Marshal(map[string]any{
		"workspace": ws,
		"changes": []map[string]any{
			{
				"changeId":    "c1",
				"sequence":    1,
				"threadId":    "thr-main",
				"turnId":      "turn-1",
				"itemId":      "edit-1",
				"workspace":   ws,
				"sourceKind":  "MchangesApply",
				"sourceLabel": "mchanges apply",
				"createdAt":   1700000000,
				"paths":       []string{"src/one.go", "pkg/sub/rel.go"},
			},
		},
		"files": []map[string]any{
			{
				"path":         "src/one.go",
				"absolutePath": onePath,
				"changeIds":    []string{"c1"},
				"status":       "M",
				"unifiedDiff":  "@@ -1,2 +1,2 @@\n package src\n-// line 2 old\n+// line 2 current\n",
				"additions":    1,
				"deletions":    1,
				"scope":        "workspace",
			},
			{
				"path":         "pkg/sub/rel.go",
				"absolutePath": subRelPath,
				"changeIds":    []string{"c1"},
				"status":       "M",
				"unifiedDiff":  "@@ -1 +1 @@\n-old\n+sub1\n",
				"additions":    1,
				"deletions":    1,
				"scope":        "workspace",
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	server.mu.Lock()
	server.overrides["thread/changes/read"] = func(jsontext.Value) any {
		return jsontext.Value(changesPayload)
	}
	server.mu.Unlock()

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	t.Cleanup(cancel)
	conn, err := openDirectNativeConnection(ctx, socket, ws, nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })

	await := func(pred func(sessionapi.NativeEvent) bool) sessionapi.NativeEvent {
		t.Helper()
		return awaitDirectEvent(t, conn, pred)
	}

	// Wait for initial Saved Diff review to land.
	reviewEv := await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Review != nil && len(ev.Frame.Review.Files) == 2
	})

	notifyCmd := func(item map[string]any) {
		raw, err := json.Marshal(map[string]any{
			"threadId": "thr-main",
			"turnId":   "turn-1",
			"item":     item,
		})
		if err != nil {
			t.Fatal(err)
		}
		server.send(t, map[string]any{"jsonrpc": "2.0", "method": "item/completed", "params": jsontext.Value(raw)})
	}

	// 1. Multi-range read on file with spaces + saved-diff file.
	notifyCmd(map[string]any{
		"id": "cmd-reads", "type": "commandExecution",
		"command": `mcat src/one.go 2:3 "src/my file.go" 1:2 5:6`, "cwd": ws,
		"status": "completed", "exitCode": 0,
		"aggregatedOutput": "captured output at command time\n",
		"display": map[string]any{
			"script":       `mcat src/one.go 2:3 "src/my file.go" 1:2 5:6`,
			"segments":     []string{`mcat src/one.go 2:3 "src/my file.go" 1:2 5:6`},
			"stepKinds":    []string{"read"},
			"stepSubjects": []string{`src/one.go 2:3 "src/my file.go" 1:2 5:6`},
			"stepDetails": []any{map[string]any{
				"type": "reads",
				"targets": []map[string]any{
					{"path": "src/one.go", "ranges": []string{"2:3"}},
					{"path": "src/my file.go", "ranges": []string{"1:2", "5:6"}},
				},
			}},
			"effectiveCwd": ws,
		},
	})
	// 2. Relative read under a different command effective working directory (pkg/sub).
	notifyCmd(map[string]any{
		"id": "cmd-subdir", "type": "commandExecution",
		"command": "cat rel.go", "cwd": ws,
		"status": "completed", "exitCode": 0,
		"aggregatedOutput": "sub1\n",
		"display": map[string]any{
			"script":       "cat rel.go",
			"segments":     []string{"cat rel.go"},
			"stepKinds":    []string{"read"},
			"stepSubjects": []string{"rel.go"},
			"stepDetails": []any{map[string]any{
				"type":    "reads",
				"targets": []map[string]any{{"path": "rel.go", "ranges": []string{}}},
			}},
			"effectiveCwd": filepath.Join(ws, "pkg/sub"),
		},
	})
	// 3. Search with mixed file, directory, and glob targets.
	const searchCommand = "rg current src/one.go src/fixtures pkg/sub/logs.v2 CONTEXT*"
	notifyCmd(map[string]any{
		"id": "cmd-search", "type": "commandExecution",
		"command": searchCommand, "cwd": ws,
		"status": "completed", "exitCode": 0,
		"aggregatedOutput": "src/one.go:2:// line 2 current\n",
		"display": map[string]any{
			"script":       searchCommand,
			"segments":     []string{searchCommand},
			"stepKinds":    []string{"search"},
			"stepSubjects": []string{"current src/one.go src/fixtures pkg/sub/logs.v2 CONTEXT*"},
			"stepDetails": []any{map[string]any{
				"type":    "search",
				"query":   "current",
				"targets": []string{"src/one.go", "src/fixtures", "pkg/sub/logs.v2", "CONTEXT*"},
			}},
			"effectiveCwd": ws,
		},
	})
	// 4. Non-file operands: skill name and command -v.
	notifyCmd(map[string]any{
		"id": "cmd-skill", "type": "commandExecution",
		"command": "skills-mgr get commit", "cwd": ws,
		"status": "completed", "exitCode": 0,
		"display": map[string]any{
			"script":       "skills-mgr get commit",
			"segments":     []string{"skills-mgr get commit"},
			"stepKinds":    []string{"skill"},
			"stepSubjects": []string{"commit"},
			"stepDetails": []any{map[string]any{
				"type":    "reads",
				"targets": []map[string]any{{"path": "commit", "ranges": []string{}}},
			}},
			"effectiveCwd": ws,
		},
	})

	ev := await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 4
	})
	entries := ev.Frame.Main.Entries

	// Search entry preserves structured SearchTargets alongside Label.
	if got := entries[2].Values[0].SearchTargets; strings.Join(got, " ") != "src/one.go src/fixtures pkg/sub/logs.v2 CONTEXT*" {
		t.Fatalf("expected preserved SearchTargets, got %#v", got)
	}

	openEntry := func(seq uint64) *sessionapi.NativeDetails {
		t.Helper()
		prev := uint64(0)
		if cur := ev.Frame.Details; cur != nil {
			prev = cur.View.Revision
		}
		if err := conn.handleOpenDetails(ctx, sessionapi.NativeDetailRequest{
			Kind:   sessionapi.NativeEntryDetails,
			Source: seq,
		}); err != nil {
			t.Fatal(err)
		}
		ev = await(func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Details != nil && ev.Frame.Details.View.Revision > prev
		})
		return ev.Frame.Details
	}

	// Verify multi-range read Activity Details targets, keyboard cycling, ranged file preview, and Saved Diff.
	readDetails := openEntry(entries[0].Seq)
	targets := readDetails.View.Pages[0].Targets
	if len(targets) != 2 {
		t.Fatalf("expected 2 admitted file targets, got %#v", targets)
	}
	if targets[0].Path != onePath || !targets[0].SavedDiff || len(targets[0].Ranges) != 1 || targets[0].Ranges[0] != "2:3" {
		t.Fatalf("unexpected first target: %#v", targets[0])
	}
	if targets[1].Path != spacePath || targets[1].SavedDiff || len(targets[1].Ranges) != 2 || targets[1].Ranges[0] != "1:2" || targets[1].Ranges[1] != "5:6" {
		t.Fatalf("unexpected second target: %#v", targets[1])
	}
	// Retained command output stays intact on the Activity Details page.
	if readDetails.Output == nil || len(readDetails.Output.View.Lines) == 0 || readDetails.Output.View.Lines[0] != "captured output at command time" {
		t.Fatalf("expected retained command output in Activity Details, got %#v", readDetails.Output)
	}

	// Drive ContentDialog keyboard navigation across the 3 range actions (src/one.go:2:3, my file.go:1:2, my file.go:5:6).
	dlg := &terminalsession.ContentDialog{
		ID:     readDetails.View.ID,
		View:   &activityui.View{Painter: activityui.Painter{}},
		Output: readDetails.Output,
	}
	dlg.Update(readDetails.View)
	dlg.Layout(88)
	if !strings.Contains(dlg.TargetHint, "f open") || !strings.Contains(dlg.TargetHint, "d diff") {
		t.Fatalf("expected file and diff hints for first target, got %q", dlg.TargetHint)
	}
	// Action 0: f opens src/one.go#L2-L3, d jumps to Saved Diff for src/one.go.
	openFirst := dlg.Key("f")
	if openFirst.Action != terminalsession.DialogOpenLink || openFirst.Text != activity.DetailFileLink(onePath, 2, 3) {
		t.Fatalf("unexpected first open intent: %+v", openFirst)
	}
	diffFirst := dlg.Key("d")
	if diffFirst.Action != terminalsession.DialogOpenSavedDiff || diffFirst.Text != onePath {
		t.Fatalf("unexpected diff intent: %+v", diffFirst)
	}
	// Cycle with ] to action 1 (my file.go 1:2) and action 2 (my file.go 5:6).
	dlg.Key("]")
	if strings.Contains(dlg.TargetHint, "d diff") {
		t.Fatalf("unchanged file should not advertise d diff, got %q", dlg.TargetHint)
	}
	openRange1 := dlg.Key("f")
	if openRange1.Action != terminalsession.DialogOpenLink || openRange1.Text != activity.DetailFileLink(spacePath, 1, 2) {
		t.Fatalf("unexpected range 1 intent: %+v", openRange1)
	}
	dlg.Key("]")
	openRange2 := dlg.Key("f")
	if openRange2.Action != terminalsession.DialogOpenLink || openRange2.Text != activity.DetailFileLink(spacePath, 5, 6) {
		t.Fatalf("unexpected range 2 intent: %+v", openRange2)
	}
	// Rendered DetailDocument includes OSC 8 hyperlinks for ranges and separate [Saved Diff].
	doc := (&activityui.Painter{}).DetailDocument(readDetails.View.Pages[0].DetailPage, &readDetails.Output.View, nil, 88, 0)
	var rendered strings.Builder
	for _, line := range doc.Lines {
		rendered.WriteString(line.Text)
		rendered.WriteByte('\n')
	}
	rawDoc := rendered.String()
	if !strings.Contains(rawDoc, activity.DetailFileLink(onePath, 2, 3)) ||
		!strings.Contains(rawDoc, activity.DetailFileLink(spacePath, 5, 6)) ||
		!strings.Contains(rawDoc, activity.DetailSavedDiffLink(onePath)) {
		t.Fatalf("expected OSC 8 links for file ranges and Saved Diff in dialog document:\n%s", ansi.Strip(rawDoc))
	}

	// Open File Details for src/one.go#L2-L3 -> shows current file contents with line range 2..3 and SavedDiff=true.
	prevRev := readDetails.View.Revision
	if err := conn.handleOpenDetails(ctx, sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeFileDetails,
		Path: openFirst.Text,
	}); err != nil {
		t.Fatal(err)
	}
	ev = await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Revision > prevRev
	})
	if ev.Frame.Details.File == nil || ev.Frame.Details.File.First != 2 || ev.Frame.Details.File.Last != 3 || !ev.Frame.Details.File.SavedDiff || !strings.Contains(ev.Frame.Details.File.Source, "// line 2 current") {
		t.Fatalf("unexpected ranged File Details: %+v", ev.Frame.Details.File)
	}

	// Verify relative path under different command effective cwd (pkg/sub/rel.go) without range.
	subDetails := openEntry(entries[1].Seq)
	if len(subDetails.View.Pages[0].Targets) != 1 || subDetails.View.Pages[0].Targets[0].Path != subRelPath || !subDetails.View.Pages[0].Targets[0].SavedDiff || len(subDetails.View.Pages[0].Targets[0].Ranges) != 0 {
		t.Fatalf("expected pkg/sub/rel.go resolved against effectiveCwd without range, got %#v", subDetails.View.Pages[0].Targets)
	}
	prevRev = subDetails.View.Revision
	if err := conn.handleOpenDetails(ctx, sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeFileDetails,
		Path: activity.DetailFileLink(subRelPath, 0, 0),
	}); err != nil {
		t.Fatal(err)
	}
	ev = await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.View.Revision > prevRev
	})
	if ev.Frame.Details.File == nil || ev.Frame.Details.File.First != 0 || ev.Frame.Details.File.Last != 0 || ev.Frame.Details.File.AbsPath != subRelPath {
		t.Fatalf("expected un-ranged file open for pkg/sub/rel.go, got %+v", ev.Frame.Details.File)
	}

	// The file can disappear after the command while its saved patch remains.
	if err := os.Remove(onePath); err != nil {
		t.Fatal(err)
	}
	searchDetails := openEntry(entries[2].Seq)
	if got := searchDetails.View.Pages[0].Targets; len(got) != 2 ||
		got[0].Path != onePath || got[0].Preview || !got[0].SavedDiff ||
		got[1].Path != fixturesPath || !got[1].Preview || got[1].SavedDiff {
		t.Fatalf("expected diff-only src/one.go and preview-only src/fixtures, got %#v", got)
	}
	searchDialog := &terminalsession.ContentDialog{
		ID: searchDetails.View.ID, View: &activityui.View{Painter: activityui.Painter{}},
	}
	searchDialog.Update(searchDetails.View)
	searchDialog.Layout(88)
	if searchDialog.TargetHint != "[/] target · d diff" {
		t.Fatalf("unexpected hint for removed file: %q", searchDialog.TargetHint)
	}
	if intent := searchDialog.Key("f"); intent.Text != "" {
		t.Fatalf("removed file must not open a preview: %+v", intent)
	}
	if intent := searchDialog.Key("d"); intent.Action != terminalsession.DialogOpenSavedDiff || intent.Text != onePath {
		t.Fatalf("removed file must still open Saved Diff: %+v", intent)
	}
	searchDialog.Key("]")
	if intent := searchDialog.Key("f"); intent.Action != terminalsession.DialogOpenLink || intent.Text != activity.DetailFileLink(fixturesPath, 0, 0) {
		t.Fatalf("extensionless target must open a preview: %+v", intent)
	}

	// Verify Skill non-file operand produces no file targets.
	skillDetails := openEntry(entries[3].Seq)
	if got := skillDetails.View.Pages[0].Targets; len(got) != 0 {
		t.Fatalf("expected no file targets for Skill command, got %#v", got)
	}

	// Verify Saved Diff Pane.SelectFile focuses the requested file (switching away from first file).
	pane := changeui.NewPane(ws, diffrender.DarkTheme)
	pane.PublishReview(*reviewEv.Frame.Review)
	if !pane.SelectFile(subRelPath) {
		t.Fatalf("expected Pane.SelectFile to find %s", subRelPath)
	}
	if !pane.SelectFile(onePath) {
		t.Fatalf("expected Pane.SelectFile to find %s", onePath)
	}
	if pane.SelectFile(spacePath) {
		t.Fatalf("expected Pane.SelectFile to return false for unchanged file %s", spacePath)
	}
}
