package figureview

import (
	json "encoding/json/v2"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

type diagramNode struct {
	ID     string `json:"id"`
	Label  string `json:"label"`
	Detail string `json:"detail"`
	Tone   string `json:"tone"`
	Role   string `json:"role"`
}

type diagramEdge struct {
	From  string `json:"from"`
	To    string `json:"to"`
	Label string `json:"label"`
	Style string `json:"style"`
}

func diagramRows(f *Figure, width int) []string {
	// The shared figure parser has already checked node identities and edge references.
	if f.Fallback != "" {
		return nil
	}
	var graph struct {
		Nodes     []diagramNode `json:"nodes"`
		Edges     []diagramEdge `json:"edges"`
		Direction string        `json:"direction"`
	}
	invalid := func() []string { return strings.Split(ansi.Wrap("Invalid diagram data", width, ""), "\n") }
	if json.Unmarshal([]byte(f.Frozen), &graph) != nil || len(graph.Nodes) == 0 || len(graph.Nodes) > 24 || graph.Edges == nil || len(graph.Edges) > 48 {
		return invalid()
	}
	switch graph.Direction {
	case "", "auto", "down", "right":
	default:
		return invalid()
	}
	clean := func(s string) string { return strings.Join(strings.Fields(textsanitize.Safe(s, false)), " ") }
	names := map[string]bool{}
	numbered := false
	for i, n := range graph.Nodes {
		switch n.Tone {
		case "", "neutral", "accent", "positive", "negative", "warning":
		default:
			return invalid()
		}
		switch n.Role {
		case "", "normal", "decision", "outcome":
		default:
			return invalid()
		}
		graph.Nodes[i].Label = clean(n.Label)
		label := graph.Nodes[i].Label
		numbered = numbered || names[label]
		names[label] = true
	}
	nodes := map[string]diagramNode{}
	for i, n := range graph.Nodes {
		if numbered {
			n.Label = "#" + strconv.Itoa(i+1) + " " + n.Label
		}
		nodes[n.ID] = n
	}
	children := map[string][]diagramEdge{}
	incoming := map[string]int{}
	tree := true
	for _, e := range graph.Edges {
		if e.Style != "" && e.Style != "solid" && e.Style != "dashed" {
			return invalid()
		}
		children[e.From] = append(children[e.From], e)
		incoming[e.To]++
		if incoming[e.To] > 1 {
			tree = false
		}
	}
	if tree {
		// Pure cycles have indegree == 1 on every node; detect cycles so they
		// render via the edge-list branch instead of being skipped or looping.
		inCopy := make(map[string]int, len(graph.Nodes))
		var queue []string
		for _, n := range graph.Nodes {
			inCopy[n.ID] = incoming[n.ID]
			if incoming[n.ID] == 0 {
				queue = append(queue, n.ID)
			}
		}
		for i := 0; i < len(queue); i++ {
			for _, e := range children[queue[i]] {
				inCopy[e.To]--
				if inCopy[e.To] == 0 {
					queue = append(queue, e.To)
				}
			}
		}
		if len(queue) != len(graph.Nodes) {
			tree = false
		}
	}
	var rows []string
	write := func(depth int, line string) {
		pad := strings.Repeat(" ", min(2*depth, width/2))
		if 2*depth > width/2 {
			line = "[" + strconv.Itoa(depth) + "] " + line
		}
		for part := range strings.SplitSeq(ansi.Wrap(line, width-len(pad), ""), "\n") {
			rows = append(rows, pad+part)
		}
	}
	describe := func(n diagramNode) string {
		s := n.Label
		if n.Role != "" && n.Role != "normal" {
			s += " [" + n.Role + "]"
		}
		if n.Tone != "" && n.Tone != "neutral" {
			s += " [" + n.Tone + "]"
		}
		if detail := clean(n.Detail); detail != "" {
			s += ": " + detail
		}
		return s
	}
	arrow := func(e diagramEdge) string {
		s := "→ "
		if e.Style == "dashed" {
			s = "⇢ "
		}
		if label := clean(e.Label); label != "" {
			s += "(" + label + ") "
		}
		return s
	}
	if tree {
		var visit func(string, int, string)
		visit = func(id string, depth int, prefix string) {
			write(depth, prefix+describe(nodes[id]))
			for _, e := range children[id] {
				visit(e.To, depth+1, arrow(e))
			}
		}
		for _, n := range graph.Nodes {
			if incoming[n.ID] == 0 && len(children[n.ID]) > 0 {
				visit(n.ID, 0, "")
			}
		}
	} else {
		for _, e := range graph.Edges {
			write(0, nodes[e.From].Label+" "+arrow(e)+nodes[e.To].Label)
		}
	}
	for _, item := range graph.Nodes {
		n := nodes[item.ID]
		if incoming[n.ID] == 0 && len(children[n.ID]) == 0 {
			write(0, "Isolated: "+describe(n))
		} else if !tree && describe(n) != n.Label {
			write(0, describe(n))
		}
	}
	return rows
}
