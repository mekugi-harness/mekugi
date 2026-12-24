package webui

import "testing"

// Verify session page title, inline short details, reasoning click consistency,
// and delayed question-reply anchor jumps.
func TestBrowserUXImprovements(t *testing.T) {
	runBrowserFixture(t, "ux-improvements")
}
