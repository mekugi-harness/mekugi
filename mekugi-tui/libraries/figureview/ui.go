package figureview

import (
	json "encoding/json/v2"
	"maps"
	"math"
	"slices"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/rivo/uniseg"
)

type uiDocument struct {
	Version  int            `json:"version"`
	Type     string         `json:"type"`
	Title    string         `json:"title"`
	State    map[string]any `json:"state"`
	Bindings [][2]any       `json:"bindings"`
	Nodes    []uiNode       `json:"nodes"`
}

type uiNode struct {
	Kind     string         `json:"kind"`
	Props    map[string]any `json:"props"`
	Children []uiNode       `json:"children"`

	id      string
	control int
	display *Figure
}

// UIAction is an allowlisted host action triggered by a Button control.
type UIAction struct {
	Kind string
	Args []any
}

// UIState belongs to one transcript block. Parsed and projected trees are
// immutable; a frozen selection can copy the state without aliasing edits.
type UIState struct {
	raw           string
	doc           uiDocument
	open          map[string]bool
	edits         map[string]any
	nodes         []uiNode
	controls      []*uiNode
	pendingAction *UIAction
}

// TakeAction returns and clears the most recent host action triggered by Key.
func (s *UIState) TakeAction() *UIAction {
	action := s.pendingAction
	s.pendingAction = nil
	return action
}

// Clone shares the immutable projection until the next successful Key.
func (s *UIState) Clone() UIState { return *s }

// Reconcile applies a changed program to this block's local state. If a
// placeholder before the focused control becomes a real control, its index
// changes. Follow the original setter, not the vacated index.
func (s *UIState) Reconcile(f *Figure, focus int) int {
	if s.raw == f.Frozen {
		return focus
	}
	old := s.controls
	s.load(f, true)
	if focus < 0 || focus >= len(old) {
		return -1
	}
	same := func(n *uiNode) bool {
		from := old[focus]
		if from.Kind == "Details" {
			return n.Kind == from.Kind && n.id == from.id
		}
		key := "onChange"
		if from.Kind == "Button" {
			key = "onClick"
		}
		return n.Kind == from.Kind && n.Props[key] == from.Props[key]
	}
	// A filter can move two controls for the same state past one another.
	for i, n := range s.controls {
		if n.id == old[focus].id && same(n) {
			return i
		}
	}
	// A revised program can move the original slot as well.
	ordinal := 0
	for _, n := range old[:focus] {
		if same(n) {
			ordinal++
		}
	}
	for i, n := range s.controls {
		if same(n) {
			if ordinal == 0 {
				return i
			}
			ordinal--
		}
	}
	return -1
}

func (s *UIState) load(f *Figure, interactive bool) {
	next := UIState{raw: f.Frozen, open: s.open, edits: s.edits}
	if len(next.raw) <= 65536 && json.Unmarshal([]byte(next.raw), &next.doc, json.RejectUnknownMembers(true)) == nil &&
		next.doc.Version == 1 && next.doc.Type == "ui" && len(next.doc.State)+len(next.doc.Bindings) <= 64 {
		if next.project(interactive) {
			*s = next
			return
		}
		// A new binding may reject one edit, not all the other controls.
		// Retry individually only on conflict, in stable state-name order.
		if len(next.edits) > 0 {
			edits := next.edits
			next.edits = nil
			if next.project(interactive) {
				if len(edits) > 1 {
					next.edits = make(map[string]any)
					for _, key := range slices.Sorted(maps.Keys(edits)) {
						if _, ok := next.doc.State[key]; !ok {
							continue
						}
						candidate := next
						candidate.edits[key] = edits[key]
						if candidate.project(interactive) {
							next = candidate
						} else {
							delete(next.edits, key)
						}
					}
				}
				*s = next
				return
			}
		}
	}
	*s = UIState{raw: f.Frozen}
}

func (s *UIState) value(name string) any {
	if value, ok := s.edits[name]; ok {
		return value
	}
	return s.doc.State[name]
}

// Render paints an interactive block and reports each control's zero-based
// local row. A negative focus leaves all controls unselected.
func (s *UIState) Render(p *terminalui.Painter, f *Figure, width, focus int) ([]string, []int) {
	return s.render(p, f, width, focus, true)
}

func (s *UIState) render(p *terminalui.Painter, f *Figure, width, focus int, interactive bool) ([]string, []int) {
	width = max(1, min(76, width))
	if s.raw != f.Frozen {
		s.load(f, interactive)
	}
	if len(s.nodes) == 0 {
		return terminalui.Wrap("View unavailable", width, false), nil
	}
	if p == nil {
		p = &terminalui.Painter{}
	}
	base := *p
	base.ActionLink, base.FileLink, base.DeferFileLinks = nil, nil, false
	layout := uiLayout{painter: painter{Painter: &base}, focus: focus, positions: make([]int, len(s.controls))}
	var rows []string
	if title := figureText(s.doc.Title); title != "" {
		rows = layout.heading(title, width)
	}
	rows = append(rows, layout.group(s.nodes, width, 1, len(rows))...)
	return rows, layout.positions
}

// Re-evaluate only after changes. Reflow, focus movement and later prose do
// not replay the expressions or replace the user's state.
func (s *UIState) project(interactive bool) bool {
	e := uiEval{vars: make(map[string]any), work: 32768, space: 512 << 10}
	for k := range s.doc.State {
		v := s.value(k)
		if k == "" || !uiScalar(v) || !e.fits(v, 0, false) {
			return false
		}
		e.vars[k] = v
	}
	for _, binding := range s.doc.Bindings {
		name, _ := binding[0].(string)
		if _, exists := e.vars[name]; exists || name == "" {
			return false
		}
		value, ok := e.resolve(binding[1])
		if !ok {
			return false
		}
		e.vars[name] = value
	}

	s.controls = nil
	p := uiProjection{state: s, eval: &e, interactive: interactive}
	nodes, ok := p.group(s.doc.Nodes, "", 1)
	s.nodes = nodes
	return ok
}

type uiProjection struct {
	state       *UIState
	eval        *uiEval
	interactive bool
	count       int
}

// Expand a template in the current row scope. The budget applies to
// projected nodes, not just the small tree sent by the compiler.
func (p *uiProjection) group(source []uiNode, parent string, depth int) ([]uiNode, bool) {
	if depth > 32 || len(source) > 256 {
		return nil, false
	}
	nodes := make([]uiNode, 0, min(len(source), 256-p.count))
	for slot, n := range source {
		n.id = parent + "/" + strconv.Itoa(slot)
		if !p.expand(n, depth, &nodes) {
			return nil, false
		}
	}
	return nodes, true
}

// Template positions are stable even when a sibling disappears. Give each
// arm its own identity so focus and disclosures cannot jump between them.
func (p *uiProjection) expand(n uiNode, depth int, nodes *[]uiNode) bool {
	if depth > 32 {
		return false
	}
	switch n.Kind {
	case "If":
		test, present := n.Props["test"]
		if !present || len(n.Children) < 1 || len(n.Children) > 2 {
			return false
		}
		value, ok := p.eval.resolve(test)
		if !ok {
			return false
		}
		arm := 0
		if !uiTruthy(value) {
			if len(n.Children) == 1 {
				return true
			}
			arm = 1
		}
		child := n.Children[arm]
		child.id = n.id + "?" + strconv.Itoa(arm)
		return p.expand(child, depth+1, nodes)
	case "Repeat":
		name, _ := n.Props["as"].(string)
		e := p.eval
		if e.param != "" || name == "" || len(n.Children) != 1 {
			return false
		}
		data, ok := e.resolve(n.Props["data"])
		items, list := data.([]any)
		if !ok || !list {
			return false
		}
		e.param = name
		for i, item := range items {
			e.item = item
			child := n.Children[0]
			child.id = n.id + ":" + strconv.Itoa(e.rowIndex(items, i))
			if !p.expand(child, depth+1, nodes) {
				return false
			}
		}
		e.param, e.item = "", nil
	default:
		if !p.node(&n, depth) {
			return false
		}
		*nodes = append(*nodes, n)
	}
	return true
}

func (p *uiProjection) node(n *uiNode, depth int) bool {
	p.count++
	if p.count > 256 {
		return false
	}
	n.control = -1
	source := n.Props
	n.Props = make(map[string]any, len(source))
	for key, expr := range source {
		value, ok := p.eval.resolve(expr)
		if !ok {
			return false
		}
		n.Props[key] = value
	}
	s := p.state
	switch n.Kind {
	case "Grid", "Cards":
		if columns := n.Props["columns"]; columns != nil {
			count, ok := columns.(float64)
			if !ok || math.Trunc(count) != count || count < 1 || count > 12 {
				return false
			}
		}
	case "BarChart", "LineChart", "Table":
		if !n.projectData(p.eval) {
			return false
		}
	case "Display":
		kind, _ := source["type"].(string)
		if kind == "" || kind == "ui" || kind == "report" {
			return false
		}
		if items, ok := n.Props["items"].([]any); ok && len(items) == 0 {
			n.Kind = "Empty"
		} else {
			if order, ok := n.Props["checkOrder"].([]any); ok && !n.tally(order) {
				return false
			}
			raw, err := json.Marshal(&n.Props)
			if err != nil || len(raw) > 65536 {
				return false
			}
			n.display = Parse(string(raw))
		}
	case "Metric", "Value":
		if !uiScalar(n.Props["value"]) {
			return false
		}
	case "Image":
		src, _ := source["src"].(string)
		if src == "" || strings.HasPrefix(src, "http://") || strings.HasPrefix(src, "https://") || n.label("alt") == "" {
			return false
		}
	case "Link":
		label, _ := n.Props["label"].(string)
		url, _ := n.Props["url"].(string)
		if statusLink(FigureSource{Label: label, URL: url}) == "" {
			return false
		}
	case "Sources":
		rawItems, ok := n.Props["items"].([]any)
		if !ok || len(rawItems) > 16 {
			return false
		}
		for _, raw := range rawItems {
			rec, ok := raw.(map[string]any)
			if !ok {
				return false
			}
			label, _ := rec["label"].(string)
			if strings.TrimSpace(label) == "" {
				return false
			}
			if url, ok := rec["url"].(string); ok {
				if statusLink(FigureSource{Label: label, URL: url}) == "" {
					return false
				}
			} else if path, ok := rec["path"].(string); ok && strings.TrimSpace(path) != "" {
				if line, hasLine := rec["line"]; hasLine {
					num, ok := line.(float64)
					if !ok || math.Trunc(num) != num || num < 1 {
						return false
					}
				}
			} else {
				return false
			}
		}
	case "Checklist":
		rawItems, ok := n.Props["items"].([]any)
		if !ok || len(rawItems) > 64 {
			return false
		}
		children := make([]uiNode, 0, len(rawItems))
		for i, raw := range rawItems {
			var label, detail string
			checked := false
			switch entry := raw.(type) {
			case string:
				label = entry
			case map[string]any:
				label, _ = entry["label"].(string)
				if c, ok := entry["checked"]; ok {
					b, ok := c.(bool)
					if !ok {
						return false
					}
					checked = b
				}
				if d, ok := entry["detail"]; ok {
					detail = uiString(d)
				}
			default:
				return false
			}
			if strings.TrimSpace(label) == "" {
				return false
			}
			cid := n.id + ":" + strconv.Itoa(i)
			if override, exists := s.open[cid]; exists {
				checked = override
			}
			child := uiNode{
				Kind: "CheckItem",
				id:   cid,
				Props: map[string]any{
					"label":   label,
					"checked": checked,
					"detail":  detail,
				},
				control: -1,
			}
			if p.interactive {
				child.control = len(s.controls)
			}
			children = append(children, child)
		}
		n.Children = children
		if p.interactive {
			for i := range n.Children {
				s.controls = append(s.controls, &n.Children[i])
			}
		}
		return true
	case "Slider", "Select", "Tabs", "Toggle", "Input", "Button", "Details":
		if !n.validControl(s.doc.State, source) {
			return false
		}
		if p.interactive {
			n.control = len(s.controls)
			s.controls = append(s.controls, n)
		}
	case "Stack", "Row", "Card", "Divider", "Text", "Heading", "Markdown", "Code",
		"Badge", "Diff", "Pending", "Math":
	default:
		return false
	}
	if len(n.Children) == 0 {
		return true
	}
	children, ok := p.group(n.Children, n.id, depth+1)
	if !ok {
		return false
	}
	for _, child := range children {
		switch n.Kind {
		case "Stack", "Row", "Grid", "Card", "Details":
		case "Cards":
			if child.Kind != "Card" && child.Kind != "Pending" {
				return false
			}
		case "Text", "Heading", "Markdown", "Code", "Badge", "Button":
			if child.Kind != "Value" && child.Kind != "Text" {
				return false
			}
		default:
			return false
		}
	}
	if p.interactive && n.Kind == "Details" && !s.open[n.id] {
		children = nil
		s.controls = s.controls[:n.control+1]
	}
	n.Children = children
	return true
}

// Tally a reactive list in the native compiler's priority order before
// handing it to the same family renderer as the corresponding frozen list.
func (n *uiNode) tally(order []any) bool {
	p := n.Props
	delete(p, "checkOrder")
	items, totals := "items", "counts"
	if p["type"] == "pr" {
		items, totals = "checks", "checkCounts"
	}
	rows, ok := p[items].([]any)
	if !ok || len(rows) > 64 {
		return false
	}
	counts := make(map[string]int, len(order)+1)
	for _, entry := range order {
		state, ok := entry.(string)
		if !ok {
			return false
		}
		counts[state] = 0
	}
	for _, row := range rows {
		record, _ := row.(map[string]any)
		state, _ := record["state"].(string)
		if _, ok := counts[state]; !ok {
			return false
		}
		counts[state]++
	}
	counts["total"] = len(rows)
	p[totals] = counts
	if p["type"] == "status" {
		for _, entry := range order {
			if counts[entry.(string)] > 0 {
				p["aggregate"] = entry
				break
			}
		}
	}
	return true
}

func (n *uiNode) bounds() (float64, float64, float64) {
	lo, _ := n.Props["min"].(float64)
	hi, ok := n.Props["max"].(float64)
	if !ok {
		hi = 100
	}
	step, ok := n.Props["step"].(float64)
	if !ok {
		step = 1
	}
	return lo, hi, step
}

func (n *uiNode) validControl(state, source map[string]any) bool {
	switch n.Kind {
	case "Details":
		return len(n.Children) > 0
	case "Button":
		if action, ok := parseUIAction(n.Props["action"]); ok && action != nil {
			return true
		}
		key, _ := source["onClick"].(string)
		_, exists := state[key]
		next, present := n.Props["next"]
		return exists && present && uiScalar(next)
	}
	key, _ := source["onChange"].(string)
	_, exists := state[key]
	value := n.Props["value"]
	ref, _ := source["value"].(map[string]any)
	if !exists || ref["ref"] != key {
		return false
	}
	switch n.Kind {
	case "Slider":
		for _, key := range []string{"min", "max", "step"} {
			if _, ok := n.Props[key].(float64); !ok && n.Props[key] != nil {
				return false
			}
		}
		lo, hi, step := n.bounds()
		number, ok := value.(float64)
		return ok && lo < hi && step > 0 && !math.IsInf(hi-lo, 0) && number >= lo && number <= hi
	case "Select", "Tabs":
		options, _ := n.Props["options"].([]any)
		for _, option := range options {
			if !uiScalar(option) {
				return false
			}
		}
		if raw, present := n.Props["labels"]; present {
			labels, ok := raw.([]any)
			if !ok || len(labels) != len(options) {
				return false
			}
			for _, label := range labels {
				s, ok := label.(string)
				if label != nil && (!ok || strings.TrimSpace(s) == "") {
					return false
				}
			}
		}
		return slices.Contains(options, value)
	case "Toggle":
		_, ok := value.(bool)
		return ok
	case "Input":
		_, ok := value.(string)
		return ok
	}
	return false
}

// Key applies a change atomically and follows the same control across list
// filters. If that control disappeared, release focus rather than handing it
// to whatever moved into its old position.
func (s *UIState) Key(focus int, key string) (int, bool) {
	before := s.controls
	if !s.apply(focus, key) {
		return focus, false
	}
	for i, n := range s.controls {
		if n.id == before[focus].id {
			return i, true
		}
	}
	return -1, true
}

func (s *UIState) apply(focus int, key string) bool {
	if focus < 0 || focus >= len(s.controls) {
		return false
	}
	n := s.controls[focus]
	candidate := *s
	target, _ := n.Props["onChange"].(string)
	value := n.Props["value"]
	var next any
	switch n.Kind {
	case "Slider", "Select", "Tabs":
		dir := 1
		switch key {
		case "\x1b[D":
			dir = -1
		case "\x1b[C":
		default:
			return false
		}
		if n.Kind == "Slider" {
			lo, hi, step := n.bounds()
			next = min(hi, max(lo, value.(float64)+float64(dir)*step))
		} else {
			options := n.Props["options"].([]any)
			next = options[(slices.Index(options, value)+dir+len(options))%len(options)]
		}
	case "Input":
		text := value.(string)
		if key == "\x7f" {
			start := 0
			for g := uniseg.NewGraphemes(text); g.Next(); {
				start, _ = g.Positions()
			}
			next = text[:start]
		} else if r, size := utf8.DecodeRuneInString(key); size == len(key) && utf8.ValidString(key) && unicode.IsPrint(r) && len(text)+size <= 4096 {
			next = text + key
		} else {
			return false
		}
	default:
		if key != "\r" && key != " " {
			return false
		}
		switch n.Kind {
		case "Toggle":
			next = !value.(bool)
		case "Button":
			if action, ok := parseUIAction(n.Props["action"]); ok && action != nil {
				s.pendingAction = action
				return true
			}
			target, next = n.Props["onClick"].(string), n.Props["next"]
		case "CheckItem":
			candidate.open = maps.Clone(s.open)
			if candidate.open == nil {
				candidate.open = make(map[string]bool)
			}
			checked, _ := n.Props["checked"].(bool)
			candidate.open[n.id] = !checked
		case "Details":
			candidate.open = maps.Clone(s.open)
			if candidate.open == nil {
				candidate.open = make(map[string]bool)
			}
			candidate.open[n.id] = !s.open[n.id]
		}
	}
	if n.Kind != "Details" && n.Kind != "CheckItem" {
		if s.value(target) == next {
			return false
		}
		candidate.edits = maps.Clone(s.edits)
		if candidate.edits == nil {
			candidate.edits = make(map[string]any)
		}
		candidate.edits[target] = next
	}
	if !candidate.project(true) {
		return false
	}
	*s = candidate
	return true
}


func parseUIAction(raw any) (*UIAction, bool) {
	rec, ok := raw.(map[string]any)
	if !ok {
		return nil, false
	}
	kind, _ := rec["kind"].(string)
	args, ok := rec["args"].([]any)
	if !ok {
		return nil, false
	}
	for _, arg := range args {
		if !uiScalar(arg) {
			return nil, false
		}
	}
	switch kind {
	case "open_change", "reference", "draft_prompt":
		if len(args) != 1 {
			return nil, false
		}
		if s, ok := args[0].(string); !ok || strings.TrimSpace(s) == "" {
			return nil, false
		}
	case "open_file":
		if len(args) != 1 && len(args) != 2 {
			return nil, false
		}
		if s, ok := args[0].(string); !ok || strings.TrimSpace(s) == "" {
			return nil, false
		}
		if len(args) == 2 {
			num, ok := args[1].(float64)
			if !ok || math.Trunc(num) != num || num < 1 {
				return nil, false
			}
		}
	case "submit_choice":
		if len(args) != 1 && len(args) != 2 {
			return nil, false
		}
		if strings.TrimSpace(uiString(args[len(args)-1])) == "" {
			return nil, false
		}
	default:
		return nil, false
	}
	return &UIAction{Kind: kind, Args: args}, true
}
