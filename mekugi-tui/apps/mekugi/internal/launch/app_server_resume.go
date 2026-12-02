package launch

import (
	"strings"

	"github.com/BurntSushi/toml"
	launchoptions "github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch/options"
)

func appServerResumeConfig(args, resumeArgv []string) map[string]any {
	config := make(map[string]any)
	for override := range configOverrideValues(args) {
		key, value, ok := strings.Cut(override, "=")
		key = strings.Trim(strings.TrimSpace(key), `"'`)
		if !ok || (key != "model" && key != "model_provider" && key != "model_reasoning_effort" && key != "service_tier" && key != "bypass_hook_trust") {
			continue
		}
		config[key] = parseConfigOverrideValue(value)
	}
	if len(resumeArgv) > 0 {
		_, userArgs, err := launchoptions.SplitCommand(resumeArgv[1:])
		if err == nil && !launchoptions.HasModelOverride(userArgs) {
			delete(config, "model")
		}
	}
	return config
}

func parseConfigOverrideValue(value string) any {
	var parsed map[string]any
	if _, err := toml.Decode("value = "+value, &parsed); err == nil {
		return parsed["value"]
	}
	return strings.Trim(strings.TrimSpace(value), `"'`)
}
