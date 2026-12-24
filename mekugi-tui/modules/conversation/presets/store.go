// Package presets owns reusable prompt slots and their editing workflow.
// Authoritative input and label validation lives in mekugi-app-server's
// thread/presets/write RPC (codex_config::types::QuickDial::validate).
package presets

import "strings"

// Slot is Codex's native tui.presets value. An empty label shows the input's
// first line instead.
type Slot struct {
	Input string `json:"input"`
	Label string `json:"label"`
}

func (s Slot) Caption() string {
	text := strings.TrimSpace(s.Label)
	if text == "" {
		text = strings.TrimSpace(s.Input)
	}
	first, _, _ := strings.Cut(text, "\n")
	return first
}
