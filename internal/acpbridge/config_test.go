package acpbridge

import (
	json "encoding/json/v2"
	"os"
	"slices"
	"path/filepath"
	"strings"
	"testing"
)

func TestResolveContextWindow(t *testing.T) {
	t.Setenv(agyAutoCompactOverrideEnv, "")
	if tokens, pct := ResolveContextWindow(); tokens != defaultAgyAutoCompactTokens || pct != 0 {
		t.Fatalf("default fallback: got (%d, %v), want (%d, 0)", tokens, pct, defaultAgyAutoCompactTokens)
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

func TestAgyAdapterContextWindowAndFlags(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")

	dataDir := filepath.Join(fakeHome, ".gemini", "antigravity-cli")
	if err := os.MkdirAll(dataDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(
		filepath.Join(dataDir, "settings.json"),
		[]byte(`{"toolPermission":"always-proceed","agentMode":""}`),
		0o600,
	); err != nil {
		t.Fatal(err)
	}

	cfg := AgentConfig{
		ID:            "agy",
		Kind:          "agy",
		Args:          []string{"acp", "--agent", "mekugi"},
		ContextWindow: 350000,
	}
	adapter := agyAdapter{}

	// New session started by bridge uses 350k fallback when used <= 350k.
	if w := adapter.ResolveSessionContextWindow(cfg, "gemini-4-neon-high", 1_000_000, 120_000, true); w != 350_000 {
		t.Fatalf("bridge-started window=%d, want 350000", w)
	}
	// Already-running external session shows actual 1M model window (never clamped to 350k).
	if w := adapter.ResolveSessionContextWindow(cfg, "gemini-4-neon-high", 1_000_000, 340_000, false); w != 1_000_000 {
		t.Fatalf("external session window=%d, want 1000000", w)
	}
	// Even if used > 350k on a bridge session, never return window < used (>100%).
	if w := adapter.ResolveSessionContextWindow(cfg, "gemini-4-neon-high", 1_000_000, 400_000, true); w != 1_000_000 {
		t.Fatalf("over-cap window=%d, want 1000000", w)
	}

	modes := []byte(`{"currentModeId":"default","availableModes":[{"id":"default","name":"Default","description":"Ask before edits"}]}`)
	opts := []byte(`[{"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default","description":"Ask before edits"}]}]`)
	recModes, recOpts, flags := adapter.ReconcileSessionState(cfg, modes, opts, true, 350_000)
	if !strings.Contains(string(recModes), "Always proceed") {
		t.Fatalf("expected reconciled modes to reflect Always proceed, got %s", recModes)
	}
	if !strings.Contains(string(recOpts), "Always proceed") {
		t.Fatalf("expected reconciled configOptions to reflect Always proceed, got %s", recOpts)
	}
	wantFlags := "toolPermission=always-proceed --agent=mekugi autoCompact=350k"
	if got := strings.Join(flags, " "); got != wantFlags {
		t.Fatalf("flags=%q, want %q", got, wantFlags)
	}
}

func TestAgyEmbeddedAgentPromptAndRefresh(t *testing.T) {
	stateHome := t.TempDir()
	t.Setenv("XDG_STATE_HOME", stateHome)

	agentPath := filepath.Join(stateHome, "mekugi", "acp-agent", ".agents", "agents", "mekugi.md")
	if err := os.MkdirAll(filepath.Dir(agentPath), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(agentPath, []byte("stale"), 0o600); err != nil {
		t.Fatal(err)
	}

	root, err := ensureEmbeddedMekugiAgentDir()
	if err != nil {
		t.Fatalf("ensureEmbeddedMekugiAgentDir: %v", err)
	}
	if root != filepath.Join(stateHome, "mekugi", "acp-agent") {
		t.Fatalf("unexpected agent root: %q", root)
	}
	got, err := os.ReadFile(agentPath)
	if err != nil {
		t.Fatalf("read refreshed agent file: %v", err)
	}
	if string(got) != agyEmbeddedMekugiAgentMD {
		t.Fatalf("embedded agent file was not refreshed")
	}

	fallback := agyDefaultSystemPromptAppend()
	if strings.HasPrefix(fallback, "---") {
		t.Fatalf("fallback prompt should strip YAML frontmatter: %q", fallback)
	}
	_, body, ok := strings.Cut(string(got), "\n---\n")
	if !ok || strings.TrimSpace(body) != fallback {
		t.Fatal("fallback and embedded agent must deliver the same guidance")
	}
	if strings.Contains(string(got), "{{ environment_context }}") || strings.Contains(string(got), "<environment_facts>") {
		t.Fatal("shared agent must not contain the runtime slot or session facts")
	}
}

func TestLoadConfigAgentEnv(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "acp.json")
	raw := []byte(`{"agents":[{"id":"custom","kind":"acp","command":"bun","args":["adapter.ts"],"env":{"HTTPS_PROXY":"http://127.0.0.1:8888"}}]}`)
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatalf("write config: %v", err)
	}
	cfg, err := LoadConfig(path)
	if err != nil {
		t.Fatalf("LoadConfig: %v", err)
	}
	if len(cfg.Agents) != 1 || cfg.Agents[0].Env["HTTPS_PROXY"] != "http://127.0.0.1:8888" {
		t.Fatalf("unexpected agent env: %+v", cfg.Agents)
	}
}

func TestEnsureAgyGeminiOverlayDir(t *testing.T) {
	home := t.TempDir()
	state := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("XDG_STATE_HOME", state)

	srcGemini := filepath.Join(home, ".gemini")
	srcConfig := filepath.Join(srcGemini, "config")
	if err := os.MkdirAll(filepath.Join(srcGemini, "antigravity-cli"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(srcConfig, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(srcConfig, "hooks.json"), []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(srcConfig, "mcp_config.json"), []byte(`{"mcpServers":{"other":{"url":"http://localhost:9999/mcp"}}}`), 0o600); err != nil {
		t.Fatal(err)
	}

	def := AgyDefaultConfig("/tmp/ws", "http://127.0.0.1:43210/mcp", "tok-xyz")
	if len(def.MCPServers) != 0 {
		t.Fatalf("expected empty ACP MCPServers when overlay succeeds, got %+v", def.MCPServers)
	}
	idx := slices.Index(def.Args, "--gemini-dir")
	if idx < 0 || idx+1 >= len(def.Args) {
		t.Fatalf("expected --gemini-dir in args, got %v", def.Args)
	}
	overlay := def.Args[idx+1]

	// Verify symlinks preserve auth/state and sibling config files.
	if target, err := os.Readlink(filepath.Join(overlay, "antigravity-cli")); err != nil || target != filepath.Join(srcGemini, "antigravity-cli") {
		t.Fatalf("unexpected antigravity-cli symlink: target=%q err=%v", target, err)
	}
	if target, err := os.Readlink(filepath.Join(overlay, "config", "hooks.json")); err != nil || target != filepath.Join(srcConfig, "hooks.json") {
		t.Fatalf("unexpected hooks.json symlink: target=%q err=%v", target, err)
	}

	// Verify merged mcp_config.json preserves other servers and sets timeoutSeconds=-1.
	raw, err := os.ReadFile(filepath.Join(overlay, "config", "mcp_config.json"))
	if err != nil {
		t.Fatalf("read overlay mcp_config.json: %v", err)
	}
	var parsed struct {
		MCPServers map[string]struct {
			URL            string            `json:"url"`
			Headers        map[string]string `json:"headers"`
			TimeoutSeconds int               `json:"timeoutSeconds"`
		} `json:"mcpServers"`
	}
	if err := json.Unmarshal(raw, &parsed); err != nil {
		t.Fatalf("unmarshal overlay mcp_config.json: %v", err)
	}
	if parsed.MCPServers["other"].URL != "http://localhost:9999/mcp" {
		t.Fatalf("existing server lost: %+v", parsed.MCPServers)
	}
	cm := parsed.MCPServers["mekugi-code-mode"]
	if cm.URL != "http://127.0.0.1:43210/mcp" || cm.TimeoutSeconds != -1 || cm.Headers["Authorization"] != "Bearer tok-xyz" {
		t.Fatalf("unexpected mekugi-code-mode entry: %+v", cm)
	}
}
