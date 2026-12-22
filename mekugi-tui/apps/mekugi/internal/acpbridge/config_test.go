package acpbridge

import (
	"os"
	"path/filepath"
	"testing"
)

func TestResolveContextWindow(t *testing.T) {
	dir := t.TempDir()
	cfgPath := filepath.Join(dir, "config.toml")
	if err := os.WriteFile(cfgPath, []byte("model_context_window = 272000\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("CODEX_HOME", dir)
	t.Setenv(agyAutoCompactOverrideEnv, "")

	if tokens, pct := ResolveContextWindow(); tokens != 272000 || pct != 0 {
		t.Fatalf("from config.toml: got (%d, %v), want (272000, 0)", tokens, pct)
	}

	t.Setenv(agyAutoCompactOverrideEnv, "200K")
	if tokens, pct := ResolveContextWindow(); tokens != 200000 || pct != 0 {
		t.Fatalf("from AGY_CLI_AUTO_COMPACT_OVERRIDE=200K: got (%d, %v), want (200000, 0)", tokens, pct)
	}

	t.Setenv(agyAutoCompactOverrideEnv, "0.5M")
	if tokens, pct := ResolveContextWindow(); tokens != 500000 || pct != 0 {
		t.Fatalf("from AGY_CLI_AUTO_COMPACT_OVERRIDE=0.5M: got (%d, %v), want (500000, 0)", tokens, pct)
	}

	t.Setenv(agyAutoCompactOverrideEnv, "25%")
	if tokens, pct := ResolveContextWindow(); tokens != 0 || pct != 25 {
		t.Fatalf("from AGY_CLI_AUTO_COMPACT_OVERRIDE=25%%: got (%d, %v), want (0, 25)", tokens, pct)
	}
}
