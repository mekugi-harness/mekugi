package terminalview

import (
	"slices"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

// A block belongs to an entry, not to a width-specific run. Its position
// within that entry survives patches, sealing and trailing prose.
type answerBlock struct {
	seq    uint64
	state  figureview.UIState
	prefix *answerPrefix
}

// Keep committed Markdown and earlier views out of the hot path for UI-only
// deltas. Only the active block owns a prefix; sealing releases it.
type answerPrefix struct {
	key      answerPrefixKey
	colored  bool
	rows     []string
	controls []answerControl
}

type answerPrefixKey struct {
	text       string
	width, top int
	theme      diffrender.Theme
	colors     terminalui.Colors
	copy       bool
	scope      uint64
}

type answerControl struct {
	block      *answerBlock
	index, row int
}

type answerViews struct {
	blocks   map[uint64][]*answerBlock
	controls []answerControl
	focus    answerControl
	action   *figureview.UIAction
}

func (views *answerViews) freeze() answerViews {
	var frozen answerViews
	if len(views.blocks) != 0 {
		frozen.blocks = make(map[uint64][]*answerBlock, len(views.blocks))
	}
	for seq, blocks := range views.blocks {
		for _, block := range blocks {
			copy := &answerBlock{seq: seq, state: block.state.Clone()}
			frozen.blocks[seq] = append(frozen.blocks[seq], copy)
			if views.focus.block == block {
				frozen.focus = views.focus
				frozen.focus.block = copy
			}
		}
	}
	return frozen
}

func (v *View) answer(out *conversationLines, entry presentation.Entry, blocks []Block, width int) []string {
	p := &v.Painter
	views := &v.answers
	old := views.blocks[entry.Seq]
	current := old[:0]
	render := func(f *figureview.Figure, row int) []string {
		var block *answerBlock
		if len(current) < len(old) {
			block = old[len(current)]
		} else {
			block = &answerBlock{seq: entry.Seq}
		}
		block.prefix = nil
		current = append(current, block)
		focus := -1
		if views.focus.block == block {
			focus = block.state.Reconcile(f, views.focus.index)
			views.focus.index = focus
		}
		rows, controls := block.state.Render(&p.Painter, f, width, focus)
		for index, at := range controls {
			out.controls = append(out.controls, answerControl{block, index, len(out.lines) + row + at})
		}
		return rows
	}

	var rows []string
	if len(blocks) > 0 && blocks[0].Figure != nil {
		if f := blocks[0].Figure; f.Kind == "ui" {
			rows = render(f, 0)
		} else {
			rows = p.Block(blocks[0], width)
		}
	} else {
		key := answerPrefixKey{text: entry.Text, width: width, top: len(out.lines), theme: p.Theme, colors: p.Colors,
			copy: p.CopySource, scope: p.CopyScope}
		var prefix *answerPrefix
		if len(old) > 0 && entry.DraftView != "" {
			prefix = old[len(old)-1].prefix
		}
		if prefix != nil && prefix.key == key && (prefix.colored || p.LayoutOnly) {
			rows = prefix.rows
			current = old[:len(old)-1]
			out.controls = append(out.controls, prefix.controls...)
		} else {
			first := len(out.controls)
			p.StreamingAnswer = entry.Live && entry.DraftView == ""
			rows = figureview.Answer(&p.Painter, entry.Text, width, render)
			p.StreamingAnswer = false
			if entry.DraftView != "" {
				prefix = &answerPrefix{key: key, colored: !p.LayoutOnly, rows: slices.Clip(rows), controls: slices.Clone(out.controls[first:])}
			}
		}
		if entry.DraftView != "" && len(current) < 8 {
			// An invalid fence may commit only source and begin another
			// draft in the same delta. That draft is a new block.
			if len(current) < len(old) && old[len(current)].prefix != nil && old[len(current)].prefix.key.text != entry.Text {
				old = old[:len(current)]
			}
			rows = append(rows, render(&figureview.Figure{Kind: "ui", Frozen: entry.DraftView}, len(rows))...)
			current[len(current)-1].prefix = prefix
		}
	}
	if len(current) < len(old) {
		clear(old[len(current):])
	}
	if len(current) != 0 {
		if views.blocks == nil {
			views.blocks = make(map[uint64][]*answerBlock)
		}
		views.blocks[entry.Seq] = current
	} else {
		delete(views.blocks, entry.Seq)
	}
	return rows
}

// Only the answer itself needs repainting. Unlike an entry revision, an
// interaction never regroups subsequent operations in the conversation.
func (v *View) repaintAnswer(block *answerBlock) {
	if blocks := v.answers.blocks[block.seq]; len(blocks) > 0 && blocks[len(blocks)-1] != block {
		blocks[len(blocks)-1].prefix = nil
	}
	for key := range v.Runs {
		if key.First == block.seq {
			delete(v.Runs, key)
		}
	}
}

func (v *View) AnswerFocused() bool { return v.answers.focus.block != nil }

func (v *View) BlurAnswer() {
	if v.AnswerFocused() {
		v.repaintAnswer(v.answers.focus.block)
		v.answers.focus = answerControl{}
	}
}

// AnswerKey handles local exploration only. While focused, typing and Enter
// can never be passed on to the composer or trigger a turn.
func (v *View) AnswerKey(key string) bool {
	controls := v.answers.controls
	if len(controls) == 0 || v.FeedRows == 0 {
		return false
	}
	focus := v.answers.focus
	next := 0
	if focus.block == nil {
		if key != "\x1bi" {
			return false
		}
		// Prefer the first control of the newest visible view. A long answer
		// can place all its controls above the fold; reveal the nearest one.
		for i, control := range controls {
			if control.row >= v.Offset+v.FeedRows {
				break
			}
			if control.index == 0 || control.row >= v.Offset && controls[next].row < v.Offset {
				next = i
			}
		}
	} else {
		switch key {
		case "\x1b", "\x1bi":
			v.BlurAnswer()
			return true
		case "\x03", "\x02", "\x1b[5~", "\x1b[6~":
			v.BlurAnswer()
			return false
		case "\t", "\x1b[B", "\x1bOB":
			next = (slices.Index(controls, focus) + 1) % len(controls)
		case "\x1b[Z", "\x1b[A", "\x1bOA":
			next = (slices.Index(controls, focus) + len(controls) - 1) % len(controls)
		default:
			switch key {
			case "\x1bOC":
				key = "\x1b[C"
			case "\x1bOD":
				key = "\x1b[D"
			}
			if index, changed := focus.block.state.Key(focus.index, key); changed {
				v.answers.focus.index = index
				if act := focus.block.state.TakeAction(); act != nil {
					v.answers.action = act
				}
				v.repaintAnswer(focus.block)
			}
			return true
		}
		if controls[next].block != focus.block {
			v.repaintAnswer(focus.block)
		}
	}
	v.answers.focus = controls[next]
	v.repaintAnswer(controls[next].block)
	return true
}

// TakeAnswerAction returns and clears the last host action emitted by a
// focused UI Button.
func (v *View) TakeAnswerAction() *figureview.UIAction {
	act := v.answers.action
	v.answers.action = nil
	return act
}
