package presentation

import (
	"fmt"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/markdownsyntax"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
)

// Originals returns the canonical flat membership of a displayed value.
func Originals(value Value) []Value {
	if len(value.Members) != 0 {
		return value.Members
	}
	return []Value{value}
}

// Group joins original membership exactly once, even when groups are combined.
// The caller supplies the displayed value and decides disclosure eligibility.
func Group(value Value, members []Value) Value {
	value.Members = nil
	for _, member := range members {
		for _, original := range Originals(member) {
			original.Reads = slices.Clone(original.Reads)
			for i := range original.Reads {
				original.Reads[i].Ranges = slices.Clone(original.Reads[i].Ranges)
				original.Reads[i].RangeLines = slices.Clone(original.Reads[i].RangeLines)
			}
			original.SearchTargets = slices.Clone(original.SearchTargets)
			value.Members = append(value.Members, original)
		}
	}
	return value
}

// TargetRun compacts the first consecutive run of settled target-only operations.
// A negative count keeps an operation's disclosed output on its own row; positive
// counts describe collapsed read content. Nil counts describe source-only values.
func TargetRun(values []Value, counts []int) (Value, int) {
	count := func(i int) int {
		if counts == nil {
			return 0
		}
		return counts[i]
	}
	joins := func(i int) bool {
		b := values[i]
		return b.Kind == "reads" && !b.Running && !b.Skipped && !b.Pending && b.Approval == "" && b.Results == nil && b.ExitCode == 0 &&
			(b.Verb == "Skill" || b.Verb == "Read" && b.Exited || b.Started.IsZero() && b.Duration == 0) && count(i) >= 0
	}
	end := 1
	for end < len(values) && sameAction(values[0], values[end]) && joins(0) && joins(end) {
		end++
	}
	if end == 1 {
		return values[0], end
	}
	if counts == nil {
		counts = make([]int, end)
	}
	return MergeReads(values[:end], counts[:end]), end
}

// sameAction is shared by target compaction and verb-cell grouping.
func sameAction(a, b Value) bool {
	if a.UserShell || b.UserShell || a.Pending || b.Pending || a.Segment && b.Segment && a.Source == b.Source {
		return false
	}
	if (a.Hook == nil) != (b.Hook == nil) || a.Hook != nil && *a.Hook != *b.Hook {
		return false
	}
	return (a.Kind == "op" || a.Kind == "reads") && (b.Kind == "op" || b.Kind == "reads") &&
		a.Verb != "" && a.Verb == b.Verb && a.Workdir == b.Workdir && a.Owner == b.Owner &&
		a.Running == b.Running && a.Skipped == b.Skipped && a.Pending == b.Pending && a.Effect == b.Effect && a.Exited == b.Exited && a.BatchExit == b.BatchExit &&
		a.Requested == b.Requested && a.Approval == b.Approval && a.FailedOutcome() == b.FailedOutcome()
}

// Source: modules/activity/terminalview/blocks.go:369:407@[3e523196].
// MergeReads combines targets and their ranges after disclosure admits adjacent
// reads. counts supplies each collapsed invocation's retained line count.
func MergeReads(values []Value, counts []int) Value {
	value := Group(values[0], values)
	value.Reads, value.Timeouts = nil, nil
	value.Tail, value.TailOmitted = nil, 0
	value.TailClipped = false
	for i, member := range values {
		for _, timeout := range member.Timeouts {
			if !slices.Contains(value.Timeouts, timeout) {
				value.Timeouts = append(value.Timeouts, timeout)
			}
		}
		for _, read := range member.Reads {
			lines := read.Lines
			if len(member.Reads) == 1 && counts[i] > 0 {
				lines = counts[i]
			}
			rangeLines := make([]int, len(read.Ranges))
			copy(rangeLines, read.RangeLines)
			if len(read.Ranges) == 1 {
				rangeLines[0] = lines
			}
			if at := slices.IndexFunc(value.Reads, func(r feed.Read) bool { return r.Path == read.Path }); at >= 0 {
				value.Reads[at].Ranges = append(value.Reads[at].Ranges, read.Ranges...)
				value.Reads[at].Lines += lines
				value.Reads[at].RangeLines = append(value.Reads[at].RangeLines, rangeLines...)
			} else {
				value.Reads = append(value.Reads, feed.Read{Path: read.Path, Ranges: slices.Clone(read.Ranges), Lines: lines, RangeLines: rangeLines})
			}
		}
		if i > 0 && (value.Verb == "Skill" || value.Verb == "Read") {
			value.Duration += member.Duration
			value.Ended = member.Ended
		}
	}
	return value
}

// EditRun coalesces the first run of consecutive settled edits to one file,
// as successive writes by apply_patch or code mode. A created file stays
// created; moves, deletions and unsettled or failed edits stay separate.
func EditRun(values []Value) (Value, int) {
	end := 1
	for end < len(values) && joinsEdit(values[0], values[end]) {
		end++
	}
	if end == 1 {
		return values[0], end
	}
	return MergeEdits(values[:end]), end
}

func joinsEdit(first, next Value) bool {
	settled := func(b Value) bool {
		return b.UISpec == nil && b.EditOperation() && len(b.Members) == 0 && !b.Running && !b.Pending && !b.Requested && !b.Skipped &&
			!b.Segment && !b.Effect && b.Hook == nil && b.EditOutcome == "" && !b.FailedOutcome() && b.EditHeading() == "Edited"
	}
	update := func(b Value) bool {
		return b.Verb == "Edit" && (b.EditAction == "" || b.EditAction == diffmodel.ReviewUpdate)
	}
	created := first.Verb == "Create" && (first.EditAction == "" || first.EditAction == diffmodel.ReviewAdd)
	if !settled(first) || !settled(next) || !created && !update(first) || !update(next) ||
		first.EditPath() == "" || first.EditPath() != next.EditPath() || first.EditSource != next.EditSource ||
		first.Owner != next.Owner || first.Workdir != next.Workdir || first.UserShell != next.UserShell || first.Approval != next.Approval {
		return false
	}
	// Joined rows sum their counts, so each must state them alike.
	_, _, _, firstTail, firstCounted := EditStat(first.Label)
	_, _, _, nextTail, nextCounted := EditStat(next.Label)
	return firstCounted && nextCounted && firstTail == nextTail
}

// MergeEdits joins one file's consecutive edits: line counts add up, and the
// diffs stay in order. Members retain each original edit for its details.
func MergeEdits(values []Value) Value {
	value := Group(values[0], values)
	_, end, _ := markdownsyntax.CodeSpan(values[0].Label, 0)
	var added, removed int
	var diffs []string
	for _, member := range values {
		_, a, r, _, _ := EditStat(member.Label)
		added, removed = added+a, removed+r
		if member.Code != "" {
			diffs = append(diffs, member.Code)
		}
		value.Ended = member.Ended
	}
	_, _, _, tail, _ := EditStat(values[0].Label)
	value.Label = values[0].Label[:end] + fmt.Sprintf(" +%d -%d", added, removed) + tail
	value.Code = strings.Join(diffs, "\n")
	return value
}

// Receipts write "`path` +A -R"; app-server rows write "`path` · +A −R".
var editStatPattern = regexp.MustCompile(`^(?: ·)? \+(\d+) [-−](\d+)((?: · [^` + "`" + `]*)?)$`)

// EditStat reads a file row label as a path, line counts, and a trailing status.
func EditStat(label string) (path string, added, removed int, tail string, ok bool) {
	path, end, ok := markdownsyntax.CodeSpan(label, 0)
	if !ok {
		return "", 0, 0, "", false
	}
	match := editStatPattern.FindStringSubmatch(label[end:])
	if match == nil {
		return "", 0, 0, "", false
	}
	added, _ = strconv.Atoi(match[1])
	removed, _ = strconv.Atoi(match[2])
	return path, added, removed, match[3], true
}

// Source: modules/activity/terminalview/reasoning.go:53:79@[3e523196].
// Reasoning joins admitted sections while retaining each section's source.
func Reasoning(values []Value) Value {
	value := Group(values[0], values)
	value.Thought = 0
	for i, section := range values {
		// Each item's final section owns its observed duration.
		if i+1 == len(values) || section.Source != values[i+1].Source {
			value.Thought += section.Thought
		}
	}
	latest := values[len(values)-1]
	value.Label, value.Body, value.Live = latest.Label, latest.Body, latest.Live
	if body := strings.TrimSpace(ReasoningSummaryBody(latest.Body)); value.Label == "" && !strings.ContainsAny(body, "\r\n") {
		value.Label = body
	}
	return value
}

// Source: modules/activity/terminalview/blocks.go:129:177@[3e523196].
// GroupOperations derives shared verb headings, preserving each operation and outcome.
func GroupOperations(blocks []Value) []Value {
	blocks = slices.Clone(blocks)
	previous, previousSource, start := "", "", -1
	var last Value
	lastIndex := -1
	for i := range blocks {
		b := &blocks[i]
		b.GroupCount = 0
		if b.Kind == "filter" {
			// Attached output annotations belong to the preceding operation.
			b.GroupHeader, b.GroupStart = previous, false
			continue
		}
		heading := ""
		if b.EditOperation() {
			heading = b.EditHeading()
		} else if sameAction(last, *b) && !last.EditOperation() &&
			(b.Verb != "Run" || b.Hook != nil || b.Source == last.Source) &&
			(b.Label != "" || b.Code != "" || b.Path != "" || len(b.Reads) > 0) {
			// Separate shell calls keep separate branches, even when their
			// verbs and outcomes match. A shared branch reads as one script.
			heading = b.Verb
			if previous == "" {
				blocks[lastIndex].GroupHeader, blocks[lastIndex].GroupStart = heading, true
				for k := lastIndex + 1; k < i; k++ {
					blocks[k].GroupHeader = heading
				}
				previous = heading
			}
		}
		b.GroupHeader = heading
		b.GroupStart = heading != "" && (heading != previous || b.EditSource != previousSource ||
			b.Workdir != last.Workdir || b.UserShell != last.UserShell || b.Effect != last.Effect ||
			(b.Effect || b.EditAction != "") && b.Source != last.Source)
		previous, previousSource = heading, b.EditSource
		if b.GroupStart {
			start = i
		}
		if b.EditOperation() && (b.EditHeader || b.GroupStart || b.Source != last.Source) {
			// A coalesced file row counts each invocation it stands for.
			blocks[start].GroupCount += invocations(*b)
		}
		last, lastIndex = *b, i
	}
	return blocks
}

// invocations counts the distinct sources a displayed value stands for.
func invocations(b Value) int {
	var sources []uint64
	for _, member := range Originals(b) {
		if !slices.Contains(sources, member.Source) {
			sources = append(sources, member.Source)
		}
	}
	return len(sources)
}

const RequestedEditSuffix = " (requested)"

// editHeading keeps intent and failures from reading as completed edits.
func (b Value) EditHeading() string {
	if b.EditOutcome != "" {
		return "Edit " + b.EditOutcome
	}
	if strings.HasSuffix(b.EditSource, RequestedEditSuffix) {
		return "Edit requested"
	}
	label := b.EditLabel()
	for _, status := range []string{"failed", "declined", "pending", "ran"} {
		if strings.HasSuffix(label, " · "+status) {
			return "Edit " + status
		}
	}
	return "Edited"
}

// editLabel is a file row's label without the source its heading names.
func (b Value) EditLabel() string {
	if b.EditSource == "" {
		return b.Label
	}
	return strings.TrimSuffix(b.Label, " · "+b.EditSource)
}
