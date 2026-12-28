package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"unicode/utf8"
)

// Only the current tail is mutable. Publications hold its immutable string,
// never the splice cursor or intermediate patches.
type directUITail struct {
	Revision uint32 `json:"revision"`
	View     string `json:"view"`

	item    string
	missed  uint32
	reading bool
}

type directUIPatch struct {
	Revision uint32 `json:"revision"`
	Start    int    `json:"start"`
	Remove   int    `json:"remove"`
	Insert   string `json:"insert"`
}

func directSnapshotTail(item string, raw jsontext.Value) *directUITail {
	if len(raw) == 0 {
		return nil
	}
	tail := &directUITail{item: item}
	if json.Unmarshal(raw, tail) != nil || tail.Revision == 0 || len(tail.View) > 65536 {
		return nil
	}
	return tail
}

func (tail *directUITail) splice(p *directUIPatch) bool {
	s := tail.View
	boundary := func(i int) bool {
		return i == len(s) || (i >= 0 && i < len(s) && utf8.RuneStart(s[i]))
	}
	if p.Revision != tail.Revision+1 || !boundary(p.Start) || p.Remove < 0 ||
		p.Remove > len(s)-p.Start || !boundary(p.Start+p.Remove) || len(p.Insert) > 65536-len(s)+p.Remove {
		return false
	}
	tail.View = s[:p.Start] + p.Insert + s[p.Start+p.Remove:]
	tail.Revision = p.Revision
	return true
}

func (c *directNativeConnection) applyAgentUILocked(slot **directUITail, thread, turn, item string, patch *directUIPatch) bool {
	if patch == nil {
		return false
	}
	if *slot == nil || (*slot).item != item {
		*slot = &directUITail{item: item}
	}
	tail := *slot
	if patch.Revision <= tail.Revision {
		return false
	}
	if tail.splice(patch) {
		return true
	}
	tail.missed = max(tail.missed, patch.Revision)
	if !tail.reading {
		tail.reading = true
		go c.recoverAgentUI(thread, turn, tail, tail.missed)
	}
	return false
}

// Only a running thread/resume overlays unfinished items. Recover just this
// draft, not the entire transcript: a seal, new tail or replacement attachment
// arriving during the RPC takes precedence.
func (c *directNativeConnection) recoverAgentUI(thread, turn string, tail *directUITail, requested uint32) {
	var resp directThreadStartResponse
	var snapshot *directUITail
	if err := c.wire.Call(c.ctx, "thread/resume", map[string]string{"threadId": thread}, &resp); err == nil && resp.Thread.ID == thread {
		for _, t := range resp.Thread.Turns {
			if t.ID != turn || t.Status != "inProgress" {
				continue
			}
			for _, raw := range t.Items {
				var item struct {
					ID string         `json:"id"`
					UI jsontext.Value `json:"ui"`
				}
				if json.Unmarshal(raw, &item) == nil && item.ID == tail.item {
					snapshot = directSnapshotTail(item.ID, item.UI)
					break
				}
			}
		}
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	tail.reading = false
	rec := c.itemsByID[directItemKey{thread, tail.item}]
	if thread == c.btwThread {
		if c.btwTail != tail {
			return
		}
	} else if rec == nil || rec.turnID != turn || rec.uiTail != tail {
		return
	}
	if snapshot != nil && snapshot.Revision > tail.Revision {
		tail.Revision, tail.View = snapshot.Revision, snapshot.View
		if rec != nil {
			rec.entry.DraftView = tail.View
			rec.entry.Revision++
		}
		c.publishLocked()
	}
	if tail.missed > max(requested, tail.Revision) {
		tail.reading = true
		go c.recoverAgentUI(thread, turn, tail, tail.missed)
	}
}
