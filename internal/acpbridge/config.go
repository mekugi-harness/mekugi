// Package acpbridge manages stdio Agent Client Protocol (ACP) child processes
// and multiplexes them over authenticated Mekugi connector WebSockets.
package acpbridge

import (
	_ "embed"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

const (
	agyAutoCompactOverrideEnv   = "AGY_CLI_AUTO_COMPACT_OVERRIDE"
	defaultAgyAutoCompactTokens = int64(350_000)
)

//go:embed mekugi_agent.md
var agyAgentTemplate string

// Only the static prefix belongs in the shared --agent file. The final
// environment slot is supplied per new session by mergeSessionParams.
var agyEmbeddedMekugiAgentMD = strings.TrimSuffix(agyAgentTemplate, "\n{{ environment_context }}\n")

func agyDefaultSystemPromptAppend() string {
	body := strings.TrimSpace(agyEmbeddedMekugiAgentMD)
	if strings.HasPrefix(body, "---\n") {
		if _, rest, ok := strings.Cut(body[len("---\n"):], "\n---\n"); ok {
			return strings.TrimSpace(rest)
		}
	}
	return body
}

type MCPServerConfig struct {
	Name    string       `json:"name"`
	Type    string       `json:"type"` // "http"
	URL     string       `json:"url"`
	Headers []HTTPHeader `json:"headers,omitempty"`
}

type HTTPHeader struct {
	Name  string `json:"name"`
	Value string `json:"value"`
}

type AgentConfig struct {
	ID                 string            `json:"id"`
	Label              string            `json:"label"`
	Kind               string            `json:"kind"` // "agy" | "acp"
	Command            string            `json:"command"`
	Args               []string          `json:"args,omitempty"`
	Env                map[string]string `json:"env,omitempty"`
	DefaultCwd         string            `json:"defaultCwd,omitempty"`
	AutoAuthMethod     string            `json:"autoAuthMethod,omitempty"` // e.g. "oauth-personal" for agy
	MCPServers         []MCPServerConfig `json:"mcpServers,omitempty"`
	SystemPromptAppend   string            `json:"systemPromptAppend,omitempty"`
	AutoReview           *bool             `json:"autoReview,omitempty"`
	ContextWindow        int64             `json:"contextWindow,omitempty"`
	ContextWindowPercent float64           `json:"contextWindowPercent,omitempty"`
}

type Config struct {
	Agents              []AgentConfig `json:"agents"`
	FigureDir           string        `json:"figureDir,omitempty"`
	StateDir            string        `json:"stateDir,omitempty"`
	FigureUpstreamURL   string        `json:"figureUpstreamUrl,omitempty"`
	FigureUpstreamToken string        `json:"figureUpstreamToken,omitempty"`
	EnvironmentFactsBin string        `json:"-"`
	OnClose             func() error  `json:"-"`
}

// AgentInfo describes a configured ACP agent and its current readiness state.
type AgentInfo struct {
	ID                string         `json:"id"`
	Label             string         `json:"label"`
	Kind              string         `json:"kind"`
	Ready             bool           `json:"ready"`
	Error             string         `json:"error,omitempty"`
	DefaultCwd           string         `json:"defaultCwd,omitempty"`
	ContextWindow        int64          `json:"contextWindow,omitempty"`
	ContextWindowPercent float64        `json:"contextWindowPercent,omitempty"`
	AgentInfo            jsontext.Value `json:"agentInfo,omitzero"`
	AgentCapabilities jsontext.Value `json:"agentCapabilities,omitzero"`
	AuthMethods       jsontext.Value `json:"authMethods,omitzero"`
	Catalog           jsontext.Value `json:"catalog,omitzero"`
}

// LoadConfig reads a JSON ACP bridge configuration file from path.
func LoadConfig(path string) (Config, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return Config{}, fmt.Errorf("read acp config: %w", err)
	}
	var cfg Config
	if err := json.Unmarshal(data, &cfg, json.RejectUnknownMembers(true)); err != nil {
		return Config{}, fmt.Errorf("parse acp config: %w", err)
	}
	return cfg, nil
}

// AgyDefaultConfig builds the default Mekugi-aligned Antigravity (agy acp) profile.
func AgyDefaultConfig(defaultCwd string, mcpURL string, mcpToken string) AgentConfig {
	args := []string{
		"acp",
		"--stdio",
		"--process-per-session",
		"--include-default-customizations=false",
	}
	systemPromptAppend := agyDefaultSystemPromptAppend()
	if agentDir, err := ensureEmbeddedMekugiAgentDir(); err == nil && agentDir != "" {
		args = append(args, "--add-dir", agentDir, "--agent", "mekugi")
		// Embedded mekugi.md already supplies the Mekugi Code Mode prompt; omit
		// the fallback append to avoid duplicating the same guidance in turn 1.
		systemPromptAppend = ""
	}
	var servers []MCPServerConfig
	if url := strings.TrimSpace(mcpURL); url != "" {
		if geminiDir, err := ensureAgyGeminiOverlayDir(url, strings.TrimSpace(mcpToken)); err == nil && geminiDir != "" {
			args = append(args, "--gemini-dir", geminiDir)
		} else {
			srv := MCPServerConfig{
				Name: "mekugi-code-mode",
				Type: "http",
				URL:  url,
			}
			if token := strings.TrimSpace(mcpToken); token != "" {
				srv.Headers = []HTTPHeader{{
					Name:  "Authorization",
					Value: "Bearer " + token,
				}}
			}
			servers = append(servers, srv)
		}
	}
	autoReview := true
	ctxTokens, ctxPercent := ResolveContextWindow()
	return AgentConfig{
		ID:                   "agy",
		Label:                "Antigravity",
		Kind:                 "agy",
		Command:              "agy",
		Args:                 args,
		DefaultCwd:           defaultCwd,
		AutoAuthMethod:       "oauth-personal",
		MCPServers:           servers,
		SystemPromptAppend:   systemPromptAppend,
		AutoReview:           &autoReview,
		ContextWindow:        ctxTokens,
		ContextWindowPercent: ctxPercent,
	}
}

// parseAgyAutoCompactOverride parses agy's AGY_CLI_AUTO_COMPACT_OVERRIDE syntax:
// exact token count ("272000"), K/M shorthand ("272K", "0.5M"), or percentage ("80%").
func parseAgyAutoCompactOverride(raw string) (tokens int64, percent float64) {
	s := strings.TrimSpace(raw)
	if s == "" {
		return 0, 0
	}
	if before, ok := strings.CutSuffix(s, "%"); ok {
		if pct, err := strconv.ParseFloat(strings.TrimSpace(before), 64); err == nil && pct > 0 && pct <= 100 {
			return 0, pct
		}
		return 0, 0
	}
	upper := strings.ToUpper(s)
	mult := 1.0
	switch {
	case strings.HasSuffix(upper, "K"):
		mult = 1_000
		upper = strings.TrimSpace(strings.TrimSuffix(upper, "K"))
	case strings.HasSuffix(upper, "M"):
		mult = 1_000_000
		upper = strings.TrimSpace(strings.TrimSuffix(upper, "M"))
	}
	if val, err := strconv.ParseFloat(upper, 64); err == nil && val > 0 {
		return int64(val * mult), 0
	}
	return 0, 0
}

// ResolveContextWindow resolves the auto-compact context window for newly
// started agy sessions from AGY_CLI_AUTO_COMPACT_OVERRIDE, falling back to
// 350k tokens when unset.
func ResolveContextWindow() (tokens int64, percent float64) {
	if raw := strings.TrimSpace(os.Getenv(agyAutoCompactOverrideEnv)); raw != "" {
		if t, pct := parseAgyAutoCompactOverride(raw); t > 0 || pct > 0 {
			return t, pct
		}
	}
	return defaultAgyAutoCompactTokens, 0
}

func ensureEmbeddedMekugiAgentDir() (string, error) {
	base := defaultMekugiStateBase()
	if base == "" {
		base = os.TempDir()
	}
	root := filepath.Join(base, "mekugi", "acp-agent")
	agentsDir := filepath.Join(root, ".agents", "agents")
	if err := os.MkdirAll(agentsDir, 0o700); err != nil {
		return "", fmt.Errorf("create embedded agy agent dir: %w", err)
	}
	agentPath := filepath.Join(agentsDir, "mekugi.md")
	if existing, err := os.ReadFile(agentPath); err != nil || string(existing) != agyEmbeddedMekugiAgentMD {
		if err := os.WriteFile(agentPath, []byte(agyEmbeddedMekugiAgentMD), 0o600); err != nil {
			return "", fmt.Errorf("write embedded agy agent file: %w", err)
		}
	}
	return root, nil
}


// ensureAgyGeminiOverlayDir builds a launch-scoped ~/.gemini overlay directory
// so agy acp loads mekugi-code-mode from config/mcp_config.json with
// timeoutSeconds=-1 (disabling agy's 180s MCP tool-call timeout) while sharing
// auth, state, settings, and other MCP servers with ~/.gemini.
func ensureAgyGeminiOverlayDir(mcpURL, mcpToken string) (string, error) {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return "", fmt.Errorf("resolve home dir for agy gemini overlay: %w", err)
	}
	srcGemini := filepath.Join(home, ".gemini")
	info, err := os.Stat(srcGemini)
	if err != nil || !info.IsDir() {
		return "", fmt.Errorf("source ~/.gemini dir unavailable")
	}
	overlayRoot := agyGeminiOverlayDir()
	overlayConfig := filepath.Join(overlayRoot, "config")
	if err := os.MkdirAll(overlayConfig, 0o700); err != nil {
		return "", fmt.Errorf("create agy gemini overlay dir: %w", err)
	}
	if err := syncOverlaySymlinks(srcGemini, overlayRoot, "config"); err != nil {
		return "", err
	}
	srcConfig := filepath.Join(srcGemini, "config")
	if cfgInfo, err := os.Stat(srcConfig); err == nil && cfgInfo.IsDir() {
		if err := syncOverlaySymlinks(srcConfig, overlayConfig, "mcp_config.json"); err != nil {
			return "", err
		}
	}
	merged := map[string]any{}
	if existing, err := os.ReadFile(filepath.Join(srcConfig, "mcp_config.json")); err == nil && len(existing) > 0 {
		_ = json.Unmarshal(existing, &merged)
	}
	servers, _ := merged["mcpServers"].(map[string]any)
	if servers == nil {
		servers = map[string]any{}
	}
	entry := map[string]any{
		"url":            mcpURL,
		"timeoutSeconds": -1,
	}
	if mcpToken != "" {
		entry["headers"] = map[string]string{
			"Authorization": "Bearer " + mcpToken,
		}
	}
	servers["mekugi-code-mode"] = entry
	merged["mcpServers"] = servers

	data, err := json.Marshal(merged)
	if err != nil {
		return "", fmt.Errorf("marshal agy mcp_config.json: %w", err)
	}
	dest := filepath.Join(overlayConfig, "mcp_config.json")
	tmp := dest + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return "", fmt.Errorf("write agy mcp_config.json: %w", err)
	}
	if err := os.Rename(tmp, dest); err != nil {
		_ = os.Remove(tmp)
		return "", fmt.Errorf("commit agy mcp_config.json: %w", err)
	}
	return overlayRoot, nil
}

func syncOverlaySymlinks(srcDir, dstDir, skipName string) error {
	entries, err := os.ReadDir(srcDir)
	if err != nil {
		return fmt.Errorf("read %s: %w", srcDir, err)
	}
	wanted := make(map[string]string, len(entries))
	for _, entry := range entries {
		name := entry.Name()
		if name == skipName {
			continue
		}
		wanted[name] = filepath.Join(srcDir, name)
	}
	// Remove stale symlinks that no longer exist in srcDir.
	if dstEntries, err := os.ReadDir(dstDir); err == nil {
		for _, entry := range dstEntries {
			name := entry.Name()
			if name == skipName {
				continue
			}
			if _, ok := wanted[name]; !ok {
				if entry.Type()&os.ModeSymlink != 0 {
					_ = os.Remove(filepath.Join(dstDir, name))
				}
			}
		}
	}
	for name, target := range wanted {
		linkPath := filepath.Join(dstDir, name)
		if cur, err := os.Readlink(linkPath); err == nil && cur == target {
			continue
		}
		if fi, err := os.Lstat(linkPath); err == nil {
			if fi.Mode()&os.ModeSymlink == 0 {
				continue
			}
			_ = os.Remove(linkPath)
		}
		if err := os.Symlink(target, linkPath); err != nil {
			return fmt.Errorf("symlink %s -> %s: %w", linkPath, target, err)
		}
	}
	return nil
}

func agyGeminiOverlayDir() string {
	base := defaultMekugiStateBase()
	if base == "" {
		base = os.TempDir()
	}
	return filepath.Join(base, "mekugi", "acp-gemini")
}

func defaultMekugiStateBase() string {
	if base := os.Getenv("XDG_STATE_HOME"); base != "" {
		return base
	}
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return ""
	}
	return filepath.Join(home, ".local", "state")
}

// DefaultFigureDir returns the default local figure directory for ACP sessions.
func DefaultFigureDir() string {
	return defaultFigureDir()
}

func defaultFigureDir() string {
	base := defaultMekugiStateBase()
	if base == "" {
		return ""
	}
	return filepath.Join(base, "mekugi", "acp-figures")
}

// DefaultStateDir returns the default persistent state directory for acpbridge metadata.
func DefaultStateDir() string {
	base := defaultMekugiStateBase()
	if base == "" {
		return ""
	}
	return filepath.Join(base, "mekugi", "acp-bridge")
}
