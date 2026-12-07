package presentation

import (
	"strings"
	"testing"
)

func TestClassifyShellStripsDecorativeEchoes(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct {
		name   string
		script string
		absent string
		keep   string
	}{
		{
			name:   "newline-escaped bordered echo",
			script: `plane get MEKUGI-909; echo "\n=== COMMENTS ==="; plane comments MEKUGI-909`,
			absent: "COMMENTS",
			keep:   "plane comments MEKUGI-909",
		},
		{
			name:   "echo -e bordered separator",
			script: `echo -e "\n=== SEARCH ==="; rg -n needle src/`,
			absent: "SEARCH",
			keep:   "needle",
		},
		{
			name:   "unframed echo section label",
			script: `echo "Git status"; git status`,
			absent: "Git status",
			keep:   "Status",
		},
		{
			name:   "echo colon label",
			script: `echo "Files:"; ls -la`,
			absent: "Files:",
			keep:   "List",
		},
		{
			name:   "trailing true guard",
			script: `rg -n needle src/; true`,
			absent: "Run `true`",
			keep:   "needle",
		},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, ok := ClassifyShell(tc.script, "/workspace")
			if !ok {
				t.Fatalf("ClassifyShell(%q) = false, want true", tc.script)
			}
			if strings.Contains(got, tc.absent) {
				t.Fatalf("ClassifyShell(%q) kept decorative echo %q:\n%s", tc.script, tc.absent, got)
			}
			if !strings.Contains(got, tc.keep) {
				t.Fatalf("ClassifyShell(%q) dropped %q:\n%s", tc.script, tc.keep, got)
			}
		})
	}
}

func TestClassifyShellPreservesNonDecorativeEchoes(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct {
		name   string
		script string
		want   string
	}{
		{
			name:   "variable diagnostic echo",
			script: `echo "CODEX_SESSION_ID=$CODEX_SESSION_ID"; cat a.rs`,
			want:   "CODEX_SESSION_ID",
		},
		{
			name:   "redirected echo",
			script: `echo "=== HEADER ===" > out.txt; cat out.txt`,
			want:   "out.txt",
		},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, ok := ClassifyShell(tc.script, "/workspace")
			if !ok {
				t.Fatalf("ClassifyShell(%q) = false, want true", tc.script)
			}
			if !strings.Contains(got, tc.want) {
				t.Fatalf("ClassifyShell(%q) dropped non-decorative echo %q:\n%s", tc.script, tc.want, got)
			}
		})
	}

	if _, ok := ClassifyShell(`echo "=== A ==="; echo "=== B ==="`, "/workspace"); ok {
		t.Fatalf("ClassifyShell should not classify print-only decorative echoes")
	}
}
