package terminalview

import (
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// streamReveal holds only paint values for items with a live reveal in progress.
// The publication, output version, and detail content stay authoritative.
type streamReveal struct {
	shown, target []presentation.Value
	reasoning     bool
}

func (v *View) queueReveal(entry presentation.Entry, shown []presentation.Value) {
	pending := v.reveals[entry.Seq]
	delete(v.reveals, entry.Seq)
	if entry.Kind == "tool" && (entry.ItemComplete || entry.OutputComplete) {
		// An invocation's final output must not wait behind operation pacing.
		if _, paced := v.Paced[entry.Seq]; paced && slices.ContainsFunc(entry.Values, func(value presentation.Value) bool {
			return value.Output != 0
		}) {
			delete(v.Paced, entry.Seq)
		}
	}
	if !entry.Live || !entry.Running || entry.Restored || entry.ItemComplete || entry.OutputComplete {
		return
	}
	if pending.target != nil {
		shown = pending.shown
	}
	target := entry.Values
	var reveal streamReveal
	switch entry.Kind {
	case "reasoning":
		sameText := slices.EqualFunc(shown, target, func(a, b presentation.Value) bool {
			return a.Body == b.Body && a.Label == b.Label
		})
		if !sameText {
			reveal = streamReveal{shown: shown, target: target, reasoning: true}
		}
	case "tool":
		var next []presentation.Value
		for i, output := range target {
			if output.Output == 0 || !output.Running || output.Instant() || v.Expansion == 0 && !output.UserShell {
				continue
			}
			prior := presentation.Value{}
			if j := slices.IndexFunc(shown, func(value presentation.Value) bool {
				return value.Operation == output.Operation
			}); j >= 0 {
				prior = shown[j]
			}
			if prior.TailOmitted == output.TailOmitted && slices.Equal(prior.Tail, output.Tail) {
				continue
			}
			if next == nil {
				next = slices.Clone(target)
			}
			next[i].Tail, next[i].TailOmitted = prior.Tail, prior.TailOmitted
		}
		if next != nil {
			reveal = streamReveal{shown: next, target: target}
		}
	}
	if reveal.target != nil {
		if v.reveals == nil {
			v.reveals = make(map[uint64]streamReveal)
		}
		v.reveals[entry.Seq] = reveal
	}
}

func (v *View) dropHiddenReveals() {
	if v.Expansion != 0 {
		return
	}
	for seq, reveal := range v.reveals {
		if !reveal.reasoning && !slices.ContainsFunc(reveal.target, func(value presentation.Value) bool { return value.UserShell }) {
			delete(v.reveals, seq)
		}
	}
}

func (v *View) revealValues(entry presentation.Entry) []presentation.Value {
	if reveal, ok := v.reveals[entry.Seq]; ok {
		return reveal.shown
	}
	return entry.Values
}

func (v *View) advanceReveals() bool {
	changed := false
	for seq, reveal := range v.reveals {
		// A command batch publishes its combined output on the last operation.
		// Do not spend the output reveal while operation pacing hides that row.
		if _, paced := v.Paced[seq]; paced && !reveal.reasoning {
			continue
		}
		next := slices.Clone(reveal.target)
		var pending bool
		if reveal.reasoning {
			next, pending = reasoningFrame(next, reveal.shown)
		} else {
			for i, target := range reveal.target {
				prior := reveal.shown[i]
				// Tail offsets are absolute. If a burst replaced the whole
				// bounded tail, start at the first line still available.
				through := max(1, prior.TailOmitted+len(prior.Tail)-target.TailOmitted+1)
				if through < len(target.Tail) {
					next[i].Tail = target.Tail[:through]
					pending = true
				}
			}
		}
		if pending {
			reveal.shown = next
			v.reveals[seq] = reveal
		} else {
			delete(v.reveals, seq)
		}
		v.InvalidateRuns(seq)
		changed = true
	}
	return changed
}

func reasoningFrame(next, shown []presentation.Value) ([]presentation.Value, bool) {
	for i, value := range next {
		prior := ""
		if i < len(shown) {
			prior = shown[i].Body
		}
		// Reveal prose within a long delta without making a large backlog take
		// seconds. Rewritten text is authoritative and is not replayed.
		end := len(prior) + max(32, (len(value.Body)-len(prior)+3)/4)
		if end < len(value.Body) && strings.HasPrefix(value.Body, prior) {
			for end < len(value.Body) && !utf8.RuneStart(value.Body[end]) {
				end++
			}
			if end < len(value.Body) {
				next[i].Body, next[i].Live = value.Body[:end], true
				return next[:i+1], true
			}
		}
		if i >= len(shown) && i+1 < len(next) {
			next[i].Live = true
			return next[:i+1], true
		}
	}
	return next, false
}
