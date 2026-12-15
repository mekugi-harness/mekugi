package presentation

import "strings"

// TemporarySource reports a large temporary Create preview that starts folded.
// Original source remains available through explicit disclosure and details.
// Source: modules/activity/terminalview/paint.go:585:587@a90c78603.
func (b Value) TemporarySource() bool {
	return b.Verb == "Create" && strings.HasPrefix(b.EditPath(), "/tmp/") && strings.Count(b.Code, "\n") >= 5
}

// FoldedEditRun returns the file count and visible prefix of a Git-captured
// run. Only file rows belonging to this capture in the same invocation fold.
func FoldedEditRun(values []Value) (count, shown int) {
	const visibleFiles = 10
	canFold := func(b Value) bool {
		return b.UISpec == nil && b.GitCaptureID != "" && b.EditOperation() && b.GroupHeader == "Edited" &&
			b.ExitCode == 0 && !b.Running && !b.Pending && !b.Skipped && b.Approval == "" && b.Output == 0 &&
			len(b.Tail)+b.TailOmitted == 0 && len(b.Changes) == 0 && b.Code == "" &&
			len(b.Questions) == 0 && !b.DirectoryDeletion()
	}
	if len(values) == 0 || !canFold(values[0]) {
		return 0, 0
	}
	first, end := values[0], 1
	for end < len(values) {
		next := values[end]
		if next.GitCaptureID != first.GitCaptureID || next.GroupStart ||
			next.Source != first.Source || next.Workdir != first.Workdir || !canFold(next) {
			break
		}
		end++
	}
	return end, min(end, visibleFiles)
}
