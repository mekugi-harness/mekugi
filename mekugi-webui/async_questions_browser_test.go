package webui

import "testing"

// Compare the pending picker, resolved transcript, and rewind points.
func TestBrowserAsyncQuestions(t *testing.T) {
	compareBrowserBaseline(t, "async-questions")
}
