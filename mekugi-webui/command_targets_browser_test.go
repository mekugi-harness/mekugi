package webui

import "testing"

// Verify CommandStepDetail file targets and saved diff jumps beyond page one.
func TestBrowserCommandTargetNavigation(t *testing.T) {
	runBrowserFixture(t, "command-targets")
}
