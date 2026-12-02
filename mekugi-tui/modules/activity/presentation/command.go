package presentation

import "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"

// Operations parses one invocation, merging adjacent read targets without
// turning those targets into separately navigable invocations.
// Source: apps/mekugi/internal/router/live_activity_blocks.go:224:239@6d403a5a.
func Operations(text string) []Value {
	content := feed.ParseOperations(text)
	values := make([]Value, len(content))
	for i, value := range content {
		values[i] = Value{Content: value, Operation: i + 1}
	}
	var merged []Value
	for i := 0; i < len(values); {
		first, size := TargetRun(values[i:], nil)
		// Parsed targets belong to one invocation, not separate dialog pages.
		first.Members = nil
		merged = append(merged, first)
		i += size
	}
	return merged
}
