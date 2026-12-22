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

const agyDefaultSystemPromptAppend = "Batch workspace inspection, search, and edits in mekugi-mcp exec cells using global fs/utils and tools.exec_command/tools.apply_patch. For structured diagrams, tables, or reports, call figure(spec) inside exec; mekugi-mcp saves each figure and prints [Figure: <title>](mekugi:figure/<id>) in the exec tool result. Include that link on its own line in your reply. Keep responses direct and avoid verbose tool narration."

const agyEmbeddedMekugiAgentMD = `---
name: mekugi
description: "Mekugi Code Mode agent using mekugi-mcp for workspace execution and figures."
mainAgent: true
subagent: false
tools: []
---
You are running inside Mekugi. Use the attached mekugi-devbox MCP server (exec, wait, list_boxes) for all workspace inspection, shell commands, file edits, and structured visualizations via figure(spec).

- Batch workspace inspection, searches, and edits into concise JavaScript exec cells using global fs/utils (e.g. fs.readFile(path, "utf8"), utils.replaceFile) and tools.exec_command/tools.apply_patch.
- For diagrams, charts, tables, timelines, status cards, or reports, call figure(spec) inside exec (call text(figure.help()) first if you need the schema). mekugi-mcp saves each emitted figure and prints its [Figure: <title>](mekugi:figure/<id>) link in the exec tool output; include that link on its own line in your reply.
- Keep responses concise and direct; avoid verbose tool narration.
`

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
	if agentDir, err := ensureEmbeddedMekugiAgentDir(); err == nil && agentDir != "" {
		args = append(args, "--add-dir", agentDir, "--agent", "mekugi")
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

func defaultFigureDir() string {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return ""
	}
	return filepath.Join(home, ".local", "state", "mekugi-mcp", "figures")
}
