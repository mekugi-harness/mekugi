package launch

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// repositoryHooks returns the repository's hook directory through a testdata
// symlink. Go's test cache tracks only files inside this module, so listing the
// directory through the link keys cached results on the hook scripts.
func repositoryHooks(t *testing.T) string {
	t.Helper()
	hooks, err := filepath.Abs("testdata/githooks")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.ReadDir(hooks); err != nil {
		t.Fatal(err)
	}
	return hooks
}

func TestSnapshotCommitHookChecksStagedTree(t *testing.T) {
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	workspace := gitTestWorkspace(t)
	hooks := repositoryHooks(t)
	bin := t.TempDir()
	justPath := filepath.Join(bin, "just")
	writeTestFile(t, justPath, `#!/bin/sh
set -eu
[ "$*" != docs-check ] || exit 0
[ "$*" = test-ui-snapshots ]
[ "$MEKUGI_STAGED_SNAPSHOT_CHANGED_PATHS" = "$(dirname "$(pwd -P)")/changed" ]
[ -s "$MEKUGI_STAGED_SNAPSHOT_CHANGED_PATHS" ]
[ -z "${MEKUGI_UPDATE_UI_SNAPSHOTS-}" ]
[ -z "${GIT_INDEX_FILE-}" ]
[ "$TMPDIR" = "$(dirname "$(pwd -P)")/tmp" ]
dirname "$(pwd -P)" > "$SNAPSHOT_HOOK_TREE"
cmp rendered.txt baseline.txt
`)
	if err := os.Chmod(justPath, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("MEKUGI_UPDATE_UI_SNAPSHOTS", "1")
	t.Setenv("SNAPSHOT_HOOK_TREE", filepath.Join(bin, "tree"))
	git := func(args ...string) ([]byte, error) {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), "git", args...)
		cmd.Dir = workspace
		return cmd.CombinedOutput()
	}
	writeTestFile(t, filepath.Join(workspace, "rendered.txt"), "old\n")
	writeTestFile(t, filepath.Join(workspace, "baseline.txt"), "old\n")
	gitTestCommit(t, workspace)
	writeTestFile(t, filepath.Join(workspace, "rendered.txt"), "new\n")
	if out, err := git("add", "rendered.txt"); err != nil {
		t.Fatalf("stage source: %v: %s", err, out)
	}
	// The working tree passes, but the staged source has a stale baseline.
	writeTestFile(t, filepath.Join(workspace, "rendered.txt"), "old\n")
	if out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "stale"); err == nil || !strings.Contains(string(out), "Commit blocked") {
		t.Fatalf("stale staged snapshot was accepted: %v: %s", err, out)
	}
	writeTestFile(t, filepath.Join(workspace, "baseline.txt"), "new\n")
	if out, err := git("add", "baseline.txt"); err != nil {
		t.Fatalf("stage baseline: %v: %s", err, out)
	}
	// The staged tree now passes despite an unrelated unstaged source edit.
	if out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "current"); err != nil {
		t.Fatalf("current staged snapshot was rejected: %v: %s", err, out)
	}
	if data, err := os.ReadFile(filepath.Join(workspace, "rendered.txt")); err != nil || string(data) != "old\n" {
		t.Fatalf("hook changed the working tree: %q: %v", data, err)
	}
	tree, err := os.ReadFile(filepath.Join(bin, "tree"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(strings.TrimSpace(string(tree))); !os.IsNotExist(err) {
		t.Fatalf("hook left its temporary checkout: %v", err)
	}
}

func TestDocumentationCommitHookChecksStagedDocsOnly(t *testing.T) {
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	workspace := gitTestWorkspace(t)
	hooks := repositoryHooks(t)
	bin := t.TempDir()
	justPath := filepath.Join(bin, "just")
	writeTestFile(t, justPath, `#!/bin/sh
set -eu
case "$*" in
  docs-check)
    printf 'docs\n' >> "$DOC_HOOK_LOG"
    [ ! -f guide.md ] || ! grep -q broken guide.md
    ;;
  test-ui-snapshots)
    printf 'snapshots\n' >> "$DOC_HOOK_LOG"
    ;;
  *) exit 9 ;;
esac
`)
	if err := os.Chmod(justPath, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	log := filepath.Join(bin, "checks")
	t.Setenv("DOC_HOOK_LOG", log)
	git := func(args ...string) ([]byte, error) {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), "git", args...)
		cmd.Dir = workspace
		return cmd.CombinedOutput()
	}
	writeTestFile(t, filepath.Join(workspace, "source.go"), "package fixture\n")
	gitTestCommit(t, workspace)
	commit := func(wantDocs, wantFailure bool) {
		t.Helper()
		if err := os.WriteFile(log, nil, 0o600); err != nil {
			t.Fatal(err)
		}
		out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "check")
		if (err != nil) != wantFailure {
			t.Fatalf("commit failure=%v, want %v: %s", err, wantFailure, out)
		}
		checks, err := os.ReadFile(log)
		if err != nil {
			t.Fatal(err)
		}
		if strings.Contains(string(checks), "docs\n") != wantDocs {
			t.Fatalf("checks=%q, want docs=%v", checks, wantDocs)
		}
	}
	stage := func(path string) {
		t.Helper()
		if out, err := git("add", path); err != nil {
			t.Fatalf("stage %s: %v: %s", path, err, out)
		}
	}
	writeTestFile(t, filepath.Join(workspace, "guide.md"), "broken\n")
	writeTestFile(t, filepath.Join(workspace, "source.go"), "package changed\n")
	stage("source.go")
	commit(false, false)
	writeTestFile(t, filepath.Join(workspace, "testdata", "example.md"), "broken\n")
	stage("testdata/example.md")
	commit(false, false)
	stage("guide.md")
	writeTestFile(t, filepath.Join(workspace, "guide.md"), "valid\n")
	commit(true, true)
	stage("guide.md")
	writeTestFile(t, filepath.Join(workspace, "guide.md"), "broken\n")
	commit(true, false)
	if out, err := git("rm", "-f", "guide.md"); err != nil {
		t.Fatalf("remove staged doc: %v: %s", err, out)
	}
	commit(true, false)
}

func TestSnapshotCommitHookScopesStorybookChecks(t *testing.T) {
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("MEKUGI_PRECOMMIT_AUTO_UPDATE", "0")
	workspace := gitTestWorkspace(t)
	hooks := repositoryHooks(t)
	bin := t.TempDir()
	justPath := filepath.Join(bin, "just")
	log := filepath.Join(bin, "calls")
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("STORY_HOOK_LOG", log)
	writeTestFile(t, justPath, "#!/bin/sh\nset -eu\n"+
		"printf '%s\\n' \"$*\" >> \"$STORY_HOOK_LOG\"\n"+
		"case \"$*\" in\n"+
		"  test-ui-snapshots) ;;\n"+
		"  terminal-story-frames) ! grep -q stale mekugi-webui/app/stories/terminal/catalog.json ;;\n"+
		"  'webui-story-visuals inputs') ! grep -q stale mekugi-webui/app/src/sample.svelte ;;\n"+
		"  *) exit 9 ;;\n"+
		"esac\n")
	if err := os.Chmod(justPath, 0o755); err != nil {
		t.Fatal(err)
	}
	git := func(args ...string) ([]byte, error) {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), "git", args...)
		cmd.Dir = workspace
		return cmd.CombinedOutput()
	}
	terminal := "mekugi-webui/app/stories/terminal/catalog.json"
	web := "mekugi-webui/app/src/sample.svelte"
	unrelated := "codex-rs/core/build-tool.toml"
	for _, path := range []string{terminal, web, unrelated} {
		writeTestFile(t, filepath.Join(workspace, path), "initial\n")
	}
	gitTestCommit(t, workspace)

	for _, tc := range []struct {
		name, path, value, wantChecks string
		wantFailure                   bool
	}{
		{"unrelated", unrelated, "changed\n", "test-ui-snapshots\n", false},
		{"terminal stale", terminal, "stale row\n", "test-ui-snapshots\nterminal-story-frames\n", true},
		{"terminal current", terminal, "reviewed row\n", "test-ui-snapshots\nterminal-story-frames\n", false},
		{"web stale", web, "stale view\n", "test-ui-snapshots\nwebui-story-visuals inputs\n", true},
		{"web current", web, "reviewed view\n", "test-ui-snapshots\nwebui-story-visuals inputs\n", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if err := os.WriteFile(log, nil, 0o600); err != nil {
				t.Fatal(err)
			}
			path := filepath.Join(workspace, tc.path)
			writeTestFile(t, path, tc.value)
			if out, err := git("add", tc.path); err != nil {
				t.Fatalf("stage: %v: %s", err, out)
			}
			// The hook must use the staged value even when worktree contents are current.
			writeTestFile(t, path, "initial\n")
			out, err := git("-c", "core.hooksPath="+hooks, "hook", "run", "pre-commit")
			if (err != nil) != tc.wantFailure {
				t.Fatalf("hook rejection=%v, want %v: %s", err, tc.wantFailure, out)
			}
			calls, err := os.ReadFile(log)
			if err != nil || string(calls) != tc.wantChecks {
				t.Fatalf("checks = %q, want %q, read error: %v", calls, tc.wantChecks, err)
			}
			if out, err := git("restore", "--staged", tc.path); err != nil {
				t.Fatalf("restore index: %v: %s", err, out)
			}
		})
	}
}

func TestSnapshotCommitHookAutoUpdatesStagedVisualBaselines(t *testing.T) {
	t.Setenv("MEKUGI_PRECOMMIT_AUTO_UPDATE", "1")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	workspace := gitTestWorkspace(t)
	hooks := repositoryHooks(t)
	bin := t.TempDir()
	justPath := filepath.Join(bin, "just")
	log := filepath.Join(bin, "calls")
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("AUTO_HOOK_LOG", log)
	writeTestFile(t, justPath, `#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$AUTO_HOOK_LOG"
case "$1" in
  test-ui-snapshots)
    ;;
  webui-story-visuals)
    case "${2-}" in
      inputs)
        cmp -s mekugi-webui/app/src/sample.svelte mekugi-webui/app/test/storybook-visuals.json
        ;;
      update)
        review_dir=$3
        [ "${4-}" = "--with-gallery" ]
        mkdir -p "$review_dir"
        printf 'png\n' > "$review_dir/sample.png"
        cp mekugi-webui/app/src/sample.svelte mekugi-webui/app/test/storybook-visuals.json
        printf 'gallery:%s\n' "$(cat mekugi-webui/app/src/sample.svelte)" > docs/assets/gallery/manifest.json
        ;;
      *) exit 9 ;;
    esac
    ;;
  *) exit 9 ;;
esac
`)
	if err := os.Chmod(justPath, 0o755); err != nil {
		t.Fatal(err)
	}
	git := func(args ...string) ([]byte, error) {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), "git", args...)
		cmd.Dir = workspace
		return cmd.CombinedOutput()
	}
	web := "mekugi-webui/app/src/sample.svelte"
	visuals := "mekugi-webui/app/test/storybook-visuals.json"
	galleryScript := "mekugi-webui/app/scripts/readme-gallery.mjs"
	manifest := "docs/assets/gallery/manifest.json"
	other := "mekugi-webui/app/src/unrelated.svelte"
	writeTestFile(t, filepath.Join(workspace, web), "v1\n")
	writeTestFile(t, filepath.Join(workspace, visuals), "v1\n")
	writeTestFile(t, filepath.Join(workspace, galleryScript), "// stub\n")
	writeTestFile(t, filepath.Join(workspace, manifest), "gallery:v1\n")
	writeTestFile(t, filepath.Join(workspace, other), "other1\n")
	gitTestCommit(t, workspace)

	// Stage v2 of sample.svelte while leaving unrelated unstaged edits in the working tree.
	writeTestFile(t, filepath.Join(workspace, web), "v2\n")
	if out, err := git("add", web); err != nil {
		t.Fatalf("stage web: %v: %s", err, out)
	}
	writeTestFile(t, filepath.Join(workspace, other), "other2-unstaged\n")
	out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "auto-update")
	if err != nil {
		t.Fatalf("commit with auto-update failed: %v: %s", err, out)
	}
	for _, want := range []string{
		"pre-commit auto-updated and staged:",
		"mekugi-webui/app/test/storybook-visuals.json",
		"docs/assets/gallery/manifest.json",
		"Review PNGs saved to:",
	} {
		if !strings.Contains(string(out), want) {
			t.Fatalf("expected %q in hook output:\n%s", want, out)
		}
	}
	committedVisuals, err := git("show", "HEAD:"+visuals)
	if err != nil || string(committedVisuals) != "v2\n" {
		t.Fatalf("HEAD:%s = %q (%v), want v2", visuals, committedVisuals, err)
	}
	committedManifest, err := git("show", "HEAD:"+manifest)
	if err != nil || string(committedManifest) != "gallery:v2\n" {
		t.Fatalf("HEAD:%s = %q (%v), want gallery:v2", manifest, committedManifest, err)
	}
	// Unrelated unstaged edit must remain untouched in the working tree and excluded from HEAD.
	if data, err := os.ReadFile(filepath.Join(workspace, other)); err != nil || string(data) != "other2-unstaged\n" {
		t.Fatalf("unrelated working tree file = %q (%v)", data, err)
	}
	committedOther, err := git("show", "HEAD:"+other)
	if err != nil || string(committedOther) != "other1\n" {
		t.Fatalf("HEAD:%s = %q (%v), want other1", other, committedOther, err)
	}

	// Pathspec commits use a temporary index and must block rather than leaving a reverse diff.
	writeTestFile(t, filepath.Join(workspace, web), "v3\n")
	if out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "pathspec", "--", web); err == nil || !strings.Contains(string(out), "pathspec commits") {
		t.Fatalf("expected pathspec commit to block cleanly: %v: %s", err, out)
	}

	// Unstaged edits to a generated baseline file must block rather than clobbering it.
	if out, err := git("add", web); err != nil {
		t.Fatalf("stage v3: %v: %s", err, out)
	}
	writeTestFile(t, filepath.Join(workspace, visuals), "hand-edited\n")
	if out, err := git("-c", "core.hooksPath="+hooks, "commit", "-m", "unstaged-baseline"); err == nil || !strings.Contains(string(out), "Commit blocked") {
		t.Fatalf("expected unstaged baseline edit to block: %v: %s", err, out)
	}
	if data, err := os.ReadFile(filepath.Join(workspace, visuals)); err != nil || string(data) != "hand-edited\n" {
		t.Fatalf("unstaged baseline was overwritten: %q (%v)", data, err)
	}
}
