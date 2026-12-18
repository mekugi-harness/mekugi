package launch

import (
	"slices"
	"strings"
)

// Each native process establishes its own informational capability. Inherited
// copies, including those from a tool shell or another backend, are discarded,
// and headless runs explicitly opt out of automatic thread title generation.
func codexEnvironmentCapability(inherited []string) []string {
	result := slices.DeleteFunc(slices.Clone(inherited), func(entry string) bool {
		return strings.HasPrefix(entry, "MEKUGI_ENVIRONMENT_FACTS=") ||
			strings.HasPrefix(entry, "MEKUGI_AUTO_TITLE=")
	})
	return append(result, "MEKUGI_ENVIRONMENT_FACTS=1", "MEKUGI_AUTO_TITLE=0")
}
