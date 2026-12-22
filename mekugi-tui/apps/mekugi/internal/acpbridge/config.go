// Package acpbridge manages stdio Agent Client Protocol (ACP) child processes
// and multiplexes them over authenticated Mekugi connector WebSockets.
package acpbridge

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

const agyDefaultSystemPromptAppend = "Batch workspace inspection, search, and edits in mekugi-mcp exec cells rather than single-step tool calls. For structured diagrams, tables, or reports, prefer figure(spec) and emit [Figure: <title>](mekugi:figure/<id>) on its own line. Keep responses direct and avoid verbose tool narration."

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
	SystemPromptAppend string            `json:"systemPromptAppend,omitempty"`
	AutoReview         *bool             `json:"autoReview,omitempty"`
}

type Config struct {
	Agents              []AgentConfig `json:"agents"`
	FigureDir           string        `json:"figureDir,omitempty"`
	FigureUpstreamURL   string        `json:"figureUpstreamUrl,omitempty"`
	FigureUpstreamToken string        `json:"figureUpstreamToken,omitempty"`
}

// AgentInfo describes a configured ACP agent and its current readiness state.
type AgentInfo struct {
	ID                string         `json:"id"`
	Label             string         `json:"label"`
	Kind              string         `json:"kind"`
	Ready             bool           `json:"ready"`
	Error             string         `json:"error,omitempty"`
	DefaultCwd        string         `json:"defaultCwd,omitempty"`
	AgentInfo         jsontext.Value `json:"agentInfo,omitzero"`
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
	if home, err := os.UserHomeDir(); err == nil && home != "" {
		for _, candidate := range []string{
			filepath.Join(home, ".gemini", "config", "agents", "mekugi.md"),
			filepath.Join(home, ".agents", "agents", "mekugi.md"),
		} {
			if info, statErr := os.Stat(candidate); statErr == nil && !info.IsDir() {
				args = append(args, "--agent", "mekugi")
				break
			}
		}
	}
	var servers []MCPServerConfig
	if url := strings.TrimSpace(mcpURL); url != "" {
		srv := MCPServerConfig{
			Name: "mekugi-devbox",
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
	return AgentConfig{
		ID:                 "agy",
		Label:              "Antigravity",
		Kind:               "agy",
		Command:            "agy",
		Args:               args,
		DefaultCwd:         defaultCwd,
		AutoAuthMethod:     "oauth-personal",
		MCPServers:         servers,
		SystemPromptAppend: agyDefaultSystemPromptAppend,
		AutoReview:         &autoReview,
	}
}

func defaultFigureDir() string {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return ""
	}
	return filepath.Join(home, ".local", "state", "mekugi-mcp", "figures")
}
