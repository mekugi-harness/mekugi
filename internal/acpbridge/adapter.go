package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// agentAdapter isolates agent-specific runtime behavior (context window rules,
// actual CLI flags/settings reconciliation, and cold-load usage recovery) out
// of the generic ACP bridge transport.
type agentAdapter interface {
	ResolveSessionID(context.Context, *agentProcess, string) (string, error)
	ResolveSessionContextWindow(cfg AgentConfig, modelID string, reportedSize int64, used int64, startedByBridge bool) int64
	RecoverLoadedUsage(cfg AgentConfig, sessionID string) (used int64, modelID string, ok bool)
	ExternalModTime(cfg AgentConfig, sessionID string) (time.Time, bool)
	AlwaysReloadWhenIdle() bool
	ReconcileSessionState(cfg AgentConfig, modes jsontext.Value, configOptions jsontext.Value, startedByBridge bool, effectiveWindow int64) (jsontext.Value, jsontext.Value, []string)
	SupportsQuota() bool
	FetchQuota(ctx context.Context, agent *agentProcess, forceRefresh bool) ([]AgentQuotaGroup, error)
}

func adapterForKind(kind string) agentAdapter {
	switch kind {
	case "agy":
		return agyAdapter{}
	case "gemini":
		return geminiAdapter{}
	default:
		return defaultAdapter{}
	}
}

type defaultAdapter struct{}

func (defaultAdapter) ResolveSessionID(_ context.Context, _ *agentProcess, id string) (string, error) {
	return id, nil
}

func (defaultAdapter) ResolveSessionContextWindow(cfg AgentConfig, _ string, reportedSize int64, used int64, startedByBridge bool) int64 {
	if reportedSize > 0 {
		if startedByBridge && cfg.ContextWindow > 0 && cfg.ContextWindow < reportedSize && used <= cfg.ContextWindow {
			return cfg.ContextWindow
		}
		if used > reportedSize {
			return used
		}
		return reportedSize
	}
	if startedByBridge && cfg.ContextWindow > 0 && used <= cfg.ContextWindow {
		return cfg.ContextWindow
	}
	return 0
}

func (defaultAdapter) RecoverLoadedUsage(AgentConfig, string) (int64, string, bool) {
	return 0, "", false
}

func (defaultAdapter) ExternalModTime(AgentConfig, string) (time.Time, bool) {
	return time.Time{}, false
}

func (defaultAdapter) AlwaysReloadWhenIdle() bool {
	return false
}

func (defaultAdapter) ReconcileSessionState(_ AgentConfig, modes jsontext.Value, configOptions jsontext.Value, _ bool, _ int64) (jsontext.Value, jsontext.Value, []string) {
	return modes, configOptions, nil
}

func (defaultAdapter) SupportsQuota() bool {
	return false
}

func (defaultAdapter) FetchQuota(context.Context, *agentProcess, bool) ([]AgentQuotaGroup, error) {
	return nil, nil
}

type geminiAdapter struct {
	defaultAdapter
}

func (geminiAdapter) ResolveSessionID(ctx context.Context, agent *agentProcess, id string) (string, error) {
	if !strings.HasPrefix(id, "c_") {
		return id, nil
	}
	proc, err := agent.ensureProcess(ctx, true)
	if err != nil {
		return "", err
	}
	params, err := json.Marshal(map[string]string{"sessionId": id})
	if err != nil {
		return "", err
	}
	reply, err := proc.call(ctx, "session/resolve", params)
	if err != nil {
		return "", err
	}
	sid := extractSessionID(reply.Result, "")
	if sid != id && !strings.HasPrefix(sid, "gemini-draft:") {
		return "", fmt.Errorf("could not resolve Gemini session")
	}
	return sid, nil
}

func (geminiAdapter) AlwaysReloadWhenIdle() bool {
	return true
}

func (geminiAdapter) SupportsQuota() bool {
	return true
}

func (geminiAdapter) FetchQuota(ctx context.Context, agent *agentProcess, forceRefresh bool) ([]AgentQuotaGroup, error) {
	return fetchGeminiQuota(ctx, agent, forceRefresh)
}

type agyAdapter struct{ defaultAdapter }

type agyCLISettings struct {
	ToolPermission string `json:"toolPermission"`
	AgentMode      string `json:"agentMode"`
}

func resolveAgyDataDir(cfg AgentConfig) (string, bool) {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		return "", false
	}
	geminiDir := ".gemini"
	appDataDir := "antigravity-cli"
	for i := 0; i < len(cfg.Args); i++ {
		arg := cfg.Args[i]
		switch {
		case arg == "--gemini-dir" || arg == "--gemini_dir":
			if i+1 < len(cfg.Args) && cfg.Args[i+1] != "" {
				geminiDir = cfg.Args[i+1]
				i++
			}
		case strings.HasPrefix(arg, "--gemini-dir="):
			if v := strings.TrimPrefix(arg, "--gemini-dir="); v != "" {
				geminiDir = v
			}
		case strings.HasPrefix(arg, "--gemini_dir="):
			if v := strings.TrimPrefix(arg, "--gemini_dir="); v != "" {
				geminiDir = v
			}
		case arg == "--app-data-dir" || arg == "--app_data_dir":
			if i+1 < len(cfg.Args) && cfg.Args[i+1] != "" {
				appDataDir = cfg.Args[i+1]
				i++
			}
		case strings.HasPrefix(arg, "--app-data-dir="):
			if v := strings.TrimPrefix(arg, "--app-data-dir="); v != "" {
				appDataDir = v
			}
		case strings.HasPrefix(arg, "--app_data_dir="):
			if v := strings.TrimPrefix(arg, "--app_data_dir="); v != "" {
				appDataDir = v
			}
		}
	}
	base := geminiDir
	if !filepath.IsAbs(base) {
		base = filepath.Join(home, base)
	}
	return filepath.Join(base, appDataDir), true
}

func readAgyCLISettings(cfg AgentConfig) agyCLISettings {
	dataDir, ok := resolveAgyDataDir(cfg)
	if !ok {
		return agyCLISettings{}
	}
	data, err := os.ReadFile(filepath.Join(dataDir, "settings.json"))
	if err != nil {
		return agyCLISettings{}
	}
	var s agyCLISettings
	_ = json.Unmarshal(data, &s)
	return s
}

func agyModelRawWindow(modelID string) int64 {
	lower := strings.ToLower(modelID)
	if strings.Contains(lower, "claude") {
		return 200_000
	}
	return defaultAgyContextWindow
}

// ResolveSessionContextWindow implements the exact window contract:
//   - New sessions started by this bridge enforce AGY_CLI_AUTO_COMPACT_OVERRIDE
//     (env value or 350k fallback) unless used already exceeds it.
//   - Already-running/external sessions show their actual model/reported window
//     (or explicit host env override only if used <= override) so percentage never
//     exceeds 100% on mismatch.
func (agyAdapter) ResolveSessionContextWindow(cfg AgentConfig, modelID string, reportedSize int64, used int64, startedByBridge bool) int64 {
	rawWindow := reportedSize
	if rawWindow <= 0 {
		rawWindow = agyModelRawWindow(modelID)
	}
	if used > rawWindow {
		rawWindow = used
	}

	if startedByBridge {
		var capLimit int64
		switch {
		case cfg.ContextWindowPercent > 0 && rawWindow > 0:
			capLimit = int64(float64(rawWindow) * cfg.ContextWindowPercent / 100.0)
		case cfg.ContextWindow > 0:
			capLimit = cfg.ContextWindow
		default:
			capLimit = defaultAgyAutoCompactTokens
		}
		if capLimit > 0 && capLimit < rawWindow && used <= capLimit {
			return capLimit
		}
		return rawWindow
	}

	// Already-running / externally created session: only apply an explicit host
	// AGY_CLI_AUTO_COMPACT_OVERRIDE if it does not conflict with observed usage.
	if rawEnv := strings.TrimSpace(os.Getenv(agyAutoCompactOverrideEnv)); rawEnv != "" {
		envTokens, envPct := parseAgyAutoCompactOverride(rawEnv)
		var envCap int64
		if envPct > 0 && rawWindow > 0 {
			envCap = int64(float64(rawWindow) * envPct / 100.0)
		} else if envTokens > 0 {
			envCap = envTokens
		}
		if envCap > 0 && envCap < rawWindow && used <= envCap {
			return envCap
		}
	}
	return rawWindow
}

func (agyAdapter) RecoverLoadedUsage(cfg AgentConfig, sessionID string) (int64, string, bool) {
	return readAgyTranscriptUsageWithModel(cfg, sessionID)
}

func (agyAdapter) SupportsQuota() bool {
	return true
}

func (agyAdapter) FetchQuota(ctx context.Context, agent *agentProcess, _ bool) ([]AgentQuotaGroup, error) {
	return fetchAgyQuota(ctx, agent.cfg)
}

func (agyAdapter) AlwaysReloadWhenIdle() bool {
	return false
}

func (agyAdapter) ExternalModTime(cfg AgentConfig, sessionID string) (time.Time, bool) {
	path, ok := resolveAgyTranscriptPath(cfg, sessionID)
	if !ok {
		return time.Time{}, false
	}
	info, err := os.Stat(path)
	if err != nil {
		return time.Time{}, false
	}
	return info.ModTime(), true
}

// ReconcileSessionState surfaces the actual flags/settings active on an agy
// session (toolPermission from settings.json, --dangerously-skip-permissions,
// --sandbox, --agent, auto-compact cap) and aligns the "default" mode label &
// description with the real toolPermission instead of always claiming
// "Ask before edits and commands".
func (agyAdapter) ReconcileSessionState(
	cfg AgentConfig,
	modes jsontext.Value,
	configOptions jsontext.Value,
	startedByBridge bool,
	effectiveWindow int64,
) (jsontext.Value, jsontext.Value, []string) {
	settings := readAgyCLISettings(cfg)

	var (
		skipPerms bool
		sandbox   bool
		agentName string
	)
	for i := 0; i < len(cfg.Args); i++ {
		arg := cfg.Args[i]
		switch {
		case arg == "--dangerously-skip-permissions":
			skipPerms = true
		case arg == "--sandbox":
			sandbox = true
		case arg == "--agent" && i+1 < len(cfg.Args):
			agentName = cfg.Args[i+1]
			i++
		case strings.HasPrefix(arg, "--agent="):
			agentName = strings.TrimPrefix(arg, "--agent=")
		}
	}

	effectiveToolPerm := strings.TrimSpace(settings.ToolPermission)
	if skipPerms {
		effectiveToolPerm = "always-proceed"
	}

	var flags []string
	if effectiveToolPerm != "" {
		flags = append(flags, "toolPermission="+effectiveToolPerm)
	}
	if skipPerms {
		flags = append(flags, "--dangerously-skip-permissions")
	}
	if sandbox {
		flags = append(flags, "--sandbox")
	}
	if agentName != "" {
		flags = append(flags, "--agent="+agentName)
	}
	if startedByBridge {
		if cfg.ContextWindowPercent > 0 {
			flags = append(flags, fmt.Sprintf("autoCompact=%.0f%%", cfg.ContextWindowPercent))
		} else if cfg.ContextWindow > 0 {
			flags = append(flags, formatCompactWindowFlag("autoCompact", cfg.ContextWindow))
		}
	} else if effectiveWindow > 0 {
		flags = append(flags, formatCompactWindowFlag("window", effectiveWindow))
	}

	defaultName, defaultDesc := agyDefaultModePresentation(effectiveToolPerm)
	if defaultName != "" {
		modes = patchAgyDefaultMode(modes, defaultName, defaultDesc)
		configOptions = patchAgyDefaultModeConfigOption(configOptions, defaultName, defaultDesc)
	}
	return modes, configOptions, flags
}

func formatCompactWindowFlag(prefix string, tokens int64) string {
	if tokens >= 1_000_000 && tokens%1_000_000 == 0 {
		return fmt.Sprintf("%s=%dM", prefix, tokens/1_000_000)
	}
	if tokens >= 1_000 && tokens%1_000 == 0 {
		return fmt.Sprintf("%s=%dk", prefix, tokens/1_000)
	}
	return fmt.Sprintf("%s=%d", prefix, tokens)
}

func agyDefaultModePresentation(toolPermission string) (name, description string) {
	switch toolPermission {
	case "always-proceed":
		return "Always proceed", "Auto-approve edits and commands (toolPermission: always-proceed)."
	case "strict":
		return "Strict", "Require explicit approval for edits and commands (toolPermission: strict)."
	case "proceed-in-sandbox":
		return "Proceed in sandbox", "Allow commands in sandbox; ask outside (toolPermission: proceed-in-sandbox)."
	case "request-review":
		return "Request review", "Ask before edits and commands (toolPermission: request-review)."
	default:
		return "", ""
	}
}

func patchDefaultModeEntry(entry map[string]jsontext.Value, key, name, desc string) bool {
	var id string
	if json.Unmarshal(entry[key], &id) != nil || id != "default" {
		return false
	}
	if encoded, err := json.Marshal(name); err == nil {
		entry["name"] = encoded
	}
	if encoded, err := json.Marshal(desc); err == nil {
		entry["description"] = encoded
	}
	return true
}

func patchAgyDefaultMode(raw jsontext.Value, name, desc string) jsontext.Value {
	if len(raw) == 0 || raw.Kind() != '{' {
		return raw
	}
	var m map[string]jsontext.Value
	if err := json.Unmarshal(raw, &m); err != nil {
		return raw
	}
	availRaw, ok := m["availableModes"]
	if !ok || availRaw.Kind() != '[' {
		return raw
	}
	var modes []map[string]jsontext.Value
	if err := json.Unmarshal(availRaw, &modes); err != nil {
		return raw
	}
	changed := false
	for _, entry := range modes {
		if patchDefaultModeEntry(entry, "id", name, desc) {
			changed = true
		}
	}
	if !changed {
		return raw
	}
	if encoded, err := json.Marshal(modes); err == nil {
		m["availableModes"] = encoded
	}
	if out, err := json.Marshal(m, json.Deterministic(true)); err == nil {
		return out
	}
	return raw
}

func patchAgyDefaultModeConfigOption(raw jsontext.Value, name, desc string) jsontext.Value {
	if len(raw) == 0 || raw.Kind() != '[' {
		return raw
	}
	var opts []map[string]jsontext.Value
	if err := json.Unmarshal(raw, &opts); err != nil {
		return raw
	}
	changed := false
	for _, opt := range opts {
		var id, category string
		_ = json.Unmarshal(opt["id"], &id)
		_ = json.Unmarshal(opt["category"], &category)
		if id != "mode" && category != "mode" {
			continue
		}
		var choices []map[string]jsontext.Value
		if err := json.Unmarshal(opt["options"], &choices); err != nil {
			continue
		}
		optChanged := false
		for _, ch := range choices {
			if patchDefaultModeEntry(ch, "value", name, desc) {
				optChanged = true
			}
		}
		if optChanged {
			if encoded, err := json.Marshal(choices); err == nil {
				opt["options"] = encoded
				changed = true
			}
		}
	}
	if !changed {
		return raw
	}
	if out, err := json.Marshal(opts); err == nil {
		return out
	}
	return raw
}
