package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func writeFakeEnvironmentFactsBin(t *testing.T, body string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "mekugi-app-server")
	if err := os.WriteFile(path, []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
		t.Fatalf("write fake mekugi-app-server: %v", err)
	}
	return path
}

func TestCollectEnvironmentContextInvokesAppServerFlag(t *testing.T) {
	dir := t.TempDir()
	bin := writeFakeEnvironmentFactsBin(t, `
if [ "$1" != "--environment-context" ] || [ "$2" != "--cwd" ]; then
  echo "bad args: $*" >&2
  exit 2
fi
cat <<EOF
<environment_context>
  <cwd>$3</cwd>
  <environment_facts>
    <platform>linux</platform>
    <git_repository status="absent" />
  </environment_facts>
</environment_context>
EOF
`)

	got := collectEnvironmentContext(context.Background(), bin, dir)
	if !strings.HasPrefix(got, "<environment_context>\n") ||
		!strings.Contains(got, "<cwd>"+dir+"</cwd>") ||
		!strings.HasSuffix(got, "\n</environment_context>") {
		t.Fatalf("unexpected environment_context output: %q", got)
	}
}

func TestCollectEnvironmentContextGracefulFallbackOnError(t *testing.T) {
	failBin := writeFakeEnvironmentFactsBin(t, "exit 1")
	if got := collectEnvironmentContext(context.Background(), failBin, t.TempDir()); got != "" {
		t.Fatalf("expected empty output on failure, got %q", got)
	}

	badBin := writeFakeEnvironmentFactsBin(t, "echo not-xml")
	if got := collectEnvironmentContext(context.Background(), badBin, t.TempDir()); got != "" {
		t.Fatalf("expected empty output on malformed payload, got %q", got)
	}
}

func TestMergeSessionParamsInjectsEnvironmentContextWithoutSystemPromptAppend(t *testing.T) {
	dir := t.TempDir()
	bin := writeFakeEnvironmentFactsBin(t, `
cat <<'EOF'
<environment_context>
  <environment_facts>
    <platform>linux</platform>
    <git_repository status="absent" />
  </environment_facts>
</environment_context>
EOF
`)
	params := map[string]jsontext.Value{
		"cwd": jsontext.Value(`"` + dir + `"`),
	}
	cfg := AgentConfig{
		ID:   "agy",
		Kind: "agy",
	}
	if err := mergeSessionParams(context.Background(), params, cfg, true, "", bin); err != nil {
		t.Fatalf("mergeSessionParams: %v", err)
	}
	var meta struct {
		Antigravity struct {
			SystemPrompt struct {
				Append string `json:"append"`
			} `json:"systemPrompt"`
		} `json:"antigravity"`
	}
	if err := json.Unmarshal(params["_meta"], &meta); err != nil {
		t.Fatalf("unmarshal _meta: %v", err)
	}
	got := meta.Antigravity.SystemPrompt.Append
	if !strings.HasPrefix(got, "<environment_context>\n") ||
		!strings.Contains(got, `<git_repository status="absent" />`) ||
		!strings.HasSuffix(got, "\n</environment_context>") {
		t.Fatalf("unexpected injected append: %q", got)
	}
}
