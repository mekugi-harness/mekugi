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

	"github.com/BurntSushi/toml"
)

const agyAutoCompactOverrideEnv = "AGY_CLI_AUTO_COMPACT_OVERRIDE"

const agyDefaultSystemPromptAppend = "Batch workspace inspection, search, and edits in mekugi-code-mode exec cells using global fs/utils and tools.exec_command. For structured diagrams, tables, or reports, call figure(spec) inside exec; mekugi-code-mode saves each figure and prints [Figure: <title>](mekugi:figure/<id>) in the exec tool result. Include that link on its own line in your reply. Keep responses direct and avoid verbose tool narration."

//go:embed mekugi_agent.md
var agyEmbeddedMekugiAgentMD string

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
	FigureUpstreamURL   string        `json:"figureUpstreamUrl,omitempty"`
	FigureUpstreamToken string        `json:"figureUpstreamToken,omitempty"`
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
	systemPromptAppend := agyDefaultSystemPromptAppend
	if agentDir, err := ensureEmbeddedMekugiAgentDir(); err == nil && agentDir != "" {
		args = append(args, "--add-dir", agentDir, "--agent", "mekugi")
		// Embedded mekugi.md already supplies the Mekugi Code Mode prompt; omit
		// the fallback append to avoid duplicating the same guidance in turn 1.
		systemPromptAppend = ""
	}
	var servers []MCPServerConfig
	if url := strings.TrimSpace(mcpURL); url != "" {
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

// ResolveContextWindow resolves an optional context window cap for ACP sessions
// from agy's existing AGY_CLI_AUTO_COMPACT_OVERRIDE env var or Codex's existing
// `$CODEX_HOME/config.toml` (`model_context_window` / `model_auto_compact_token_limit`).
// Returns (0, 0) when unset so clients use the agent's advertised window.
func ResolveContextWindow() (tokens int64, percent float64) {
	if raw := strings.TrimSpace(os.Getenv(agyAutoCompactOverrideEnv)); raw != "" {
		return parseAgyAutoCompactOverride(raw)
	}
	codexHome := strings.TrimSpace(os.Getenv("CODEX_HOME"))
	if codexHome == "" {
		if home, err := os.UserHomeDir(); err == nil && home != "" {
			codexHome = filepath.Join(home, ".codex")
		}
	}
	if codexHome == "" {
		return 0, 0
	}
	var parsed struct {
		ModelContextWindow         int64 `toml:"model_context_window"`
		ModelAutoCompactTokenLimit int64 `toml:"model_auto_compact_token_limit"`
	}
	if _, err := toml.DecodeFile(filepath.Join(codexHome, "config.toml"), &parsed); err == nil {
		if parsed.ModelContextWindow > 0 {
			return parsed.ModelContextWindow, 0
		}
		if parsed.ModelAutoCompactTokenLimit > 0 {
			return parsed.ModelAutoCompactTokenLimit, 0
		}
	}
	return 0, 0
}

func ensureEmbeddedMekugiAgentDir() (string, error) {
	base := os.Getenv("XDG_STATE_HOME")
	if base == "" {
		home, err := os.UserHomeDir()
		if err != nil || home == "" {
			base = os.TempDir()
		} else {
			base = filepath.Join(home, ".local", "state")
		}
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

// DefaultFigureDir returns the default local figure directory for ACP sessions.
func DefaultFigureDir() string {
	return defaultFigureDir()
}

func defaultFigureDir() string {
	base := os.Getenv("XDG_STATE_HOME")
	if base == "" {
		home, err := os.UserHomeDir()
		if err != nil || home == "" {
			return ""
		}
		base = filepath.Join(home, ".local", "state")
	}
	return filepath.Join(base, "mekugi", "acp-figures")
}
