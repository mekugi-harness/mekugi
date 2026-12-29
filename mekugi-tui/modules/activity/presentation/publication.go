package presentation

import (
	"cmp"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
)

// Entry is a detached observation publication. Values are immutable until the
// owning record is replaced; mutations copy their slices before changing them.
// It carries no original host source or retained output handles.
type Entry struct {
	Facts
	Revision     uint64
	Values       []Value
	DraftView    string // Active UI tail, separate from committed Markdown.
	QuestionBody string // Assistant Markdown above an async question group.
}

func (e Entry) ActivityFacts() Facts { return e.Facts }

func (e Entry) Hidden() bool {
	return e.Suppressed || e.Kind == "tool" && e.Text == "" && len(e.Values) == 0
}

func (e Entry) Standalone() bool {
	return !(e.Kind == "tool" && e.Text == "" && len(e.Values) == 0)
}

func (e Entry) StatusAnimating() bool {
	if !e.Live || len(e.Values) == 0 {
		return false
	}
	last := e.Values[len(e.Values)-1]
	return last.Live && (last.Kind == "summary" || last.Kind == "progress")
}

type Agent struct {
	AgentFacts
	CurrentAction      string // Bounded native observation for the live roster.
	StatusItems        []presentation.Item
	Status, LatestKind string
	Summary            []Entry
	Skills             SkillSet
}

type AgentRow struct {
	Agent Agent
	Depth int
}

// RankRoster orders rows as a tree: each parent precedes its contiguous
// descendants, and siblings keep active (responding or waiting) work before
// idle and then final agents, preserving input order within each rank. An
// ancestor takes its best descendant's rank, so an active branch stays beside
// its parent. Rows whose parent is absent are top level, and Depth is the
// rank tree's depth.
func RankRoster(rows []AgentRow) []AgentRow {
	known := make(map[string]bool, len(rows))
	for _, row := range rows {
		known[row.Agent.Name] = true
	}
	parent := func(name string) string {
		if prefix, _, ok := strings.CutLast(name, "/"); ok && known[prefix] {
			return prefix
		}
		return ""
	}
	ranks := make(map[string]int, len(rows))
	for _, row := range rows {
		rank := 1
		if row.Agent.Responding || row.Agent.Waiting {
			rank = 0
		} else if row.Agent.Final {
			rank = 2
		}
		ranks[row.Agent.Name] = rank
	}
	for _, row := range rows {
		rank := ranks[row.Agent.Name]
		for under := parent(row.Agent.Name); under != ""; under = parent(under) {
			ranks[under] = min(ranks[under], rank)
		}
	}
	sorted := slices.Clone(rows)
	slices.SortStableFunc(sorted, func(a, b AgentRow) int {
		return cmp.Compare(ranks[a.Agent.Name], ranks[b.Agent.Name])
	})
	children := make(map[string][]AgentRow, len(sorted))
	for _, row := range sorted {
		under := parent(row.Agent.Name)
		children[under] = append(children[under], row)
	}
	ranked := make([]AgentRow, 0, len(rows))
	var visit func(string, int)
	visit = func(under string, depth int) {
		for _, row := range children[under] {
			row.Depth = depth
			ranked = append(ranked, row)
			visit(row.Agent.Name, depth+1)
		}
	}
	visit("", 0)
	return ranked
}

type Publication struct {
	Entries     []Entry
	Roster      []AgentRow
	MainSummary []Entry // Main's borrowed feed summary, including when no roster row is present.
	LastSeq     uint64
	LineCounts  map[string]diffmodel.Counts
	NetCounts   *diffmodel.Counts
}

// CloneValues detaches mutable slices and pointer-valued facts, including flat
// original membership, so replacing an observation cannot rewrite a publication.
func CloneValues(values []Value) []Value {
	values = slices.Clone(values)
	for i := range values {
		v := &values[i]
		v.Timeouts = slices.Clone(v.Timeouts)
		v.Reads = slices.Clone(v.Reads)
		for j := range v.Reads {
			v.Reads[j].Ranges = slices.Clone(v.Reads[j].Ranges)
			v.Reads[j].RangeLines = slices.Clone(v.Reads[j].RangeLines)
		}
		v.SearchTargets = slices.Clone(v.SearchTargets)
		v.Questions = slices.Clone(v.Questions)
		v.WaitTargets = slices.Clone(v.WaitTargets)
		v.Tail = slices.Clone(v.Tail)
		v.Changes = slices.Clone(v.Changes)
		v.Members = CloneValues(v.Members)
		v.RequestedOperations = CloneValues(v.RequestedOperations)
		if v.Results != nil {
			result := *v.Results
			v.Results = &result
		}
		if v.Hook != nil {
			hook := *v.Hook
			v.Hook = &hook
		}
	}
	return values
}
