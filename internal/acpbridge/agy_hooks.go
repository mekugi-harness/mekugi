package acpbridge

import (
	"bufio"
	"bytes"
	json "encoding/json/v2"
	"fmt"
	"io"
	"os"
	"sort"
	"strconv"
	"strings"
	"time"
)

const agyHooksLiveTailBytes = 256 << 10

type agyTranscriptHook struct {
	StepIndex int
	Hook      sessionHook
}

type agyTranscriptHookRow struct {
	StepIndex int    `json:"step_index"`
	Type      string `json:"type"`
	CreatedAt string `json:"created_at"`
	Content   string `json:"content"`
}

// parseAgyStepID parses AGY's "step-<N>" messageId into a positive step index.
func parseAgyStepID(messageID string) int {
	rest, ok := strings.CutPrefix(strings.TrimSpace(messageID), "step-")
	if !ok || rest == "" {
		return 0
	}
	n, err := strconv.Atoi(rest)
	if err != nil || n <= 0 {
		return 0
	}
	return n
}

// unwrapAgySystemMessage strips AGY's outer <SYSTEM_MESSAGE> wrapper when present.
func unwrapAgySystemMessage(content string) string {
	const openTag = "<SYSTEM_MESSAGE>"
	const closeTag = "</SYSTEM_MESSAGE>"
	body := content
	if end := strings.LastIndex(body, closeTag); end >= 0 {
		body = body[:end]
	}
	if start := strings.LastIndex(body, openTag); start >= 0 {
		body = body[start+len(openTag):]
	}
	return strings.TrimSpace(body)
}

func normalizeAgyHookEvent(raw string) string {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "stop":
		return "stop"
	case "subagentstop", "subagent_stop", "subagent-stop":
		return "subagentStop"
	case "pretooluse", "pre_tool_use", "pre-tool-use":
		return "preToolUse"
	case "posttooluse", "post_tool_use", "post-tool-use":
		return "postToolUse"
	case "userpromptsubmit", "user_prompt_submit", "user-prompt-submit":
		return "userPromptSubmit"
	case "sessionstart", "session_start", "session-start":
		return "sessionStart"
	default:
		return strings.TrimSpace(raw)
	}
}

// parseAgyHookBlock extracts a blocked hook entry from an AGY SYSTEM_MESSAGE row.
func parseAgyHookBlock(row agyTranscriptHookRow) (agyTranscriptHook, bool) {
	if row.Type != "SYSTEM_MESSAGE" || row.StepIndex <= 0 || row.Content == "" {
		return agyTranscriptHook{}, false
	}
	inner := unwrapAgySystemMessage(row.Content)
	if inner == "" {
		return agyTranscriptHook{}, false
	}

	var eventName, feedback string
	switch {
	case strings.HasPrefix(inner, "Stop hook blocked termination:"):
		eventName = "stop"
		feedback = strings.TrimSpace(strings.TrimPrefix(inner, "Stop hook blocked termination:"))
	case strings.HasPrefix(inner, "SubagentStop hook blocked termination:"):
		eventName = "subagentStop"
		feedback = strings.TrimSpace(strings.TrimPrefix(inner, "SubagentStop hook blocked termination:"))
	default:
		firstLine, rest, _ := strings.Cut(inner, "\n")
		colon := strings.Index(firstLine, ":")
		if colon <= 0 {
			return agyTranscriptHook{}, false
		}
		head := firstLine[:colon]
		lower := strings.ToLower(head)
		idx := strings.Index(lower, " hook blocked")
		if idx <= 0 {
			return agyTranscriptHook{}, false
		}
		eventName = normalizeAgyHookEvent(head[:idx])
		if eventName == "" {
			return agyTranscriptHook{}, false
		}
		tail := strings.TrimSpace(firstLine[colon+1:])
		if rest != "" {
			if tail != "" {
				feedback = tail + "\n" + strings.TrimSpace(rest)
			} else {
				feedback = strings.TrimSpace(rest)
			}
		} else {
			feedback = tail
		}
	}

	var observedAt int64
	if row.CreatedAt != "" {
		if ts, err := time.Parse(time.RFC3339Nano, row.CreatedAt); err == nil {
			observedAt = ts.UnixMilli()
		}
	}
	return agyTranscriptHook{
		StepIndex: row.StepIndex,
		Hook: sessionHook{
			Event:      eventName,
			Status:     "blocked",
			Text:       feedback,
			ObservedAt: observedAt,
		},
	}, true
}

func readAgyTranscriptHooks(cfg AgentConfig, sessionID string) []agyTranscriptHook {
	path, ok := resolveAgyTranscriptPath(cfg, sessionID)
	if !ok {
		return nil
	}
	return readAgyTranscriptHooksFromFile(path, 0, false)
}

func readAgyTranscriptHooksAfter(cfg AgentConfig, sessionID string, afterStep int) []agyTranscriptHook {
	path, ok := resolveAgyTranscriptPath(cfg, sessionID)
	if !ok {
		return nil
	}
	return readAgyTranscriptHooksFromFile(path, afterStep, true)
}

func readAgyTranscriptHooksFromFile(path string, afterStep int, tailOnly bool) []agyTranscriptHook {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer func() { _ = f.Close() }()

	if tailOnly {
		if info, err := f.Stat(); err == nil && info.Size() > agyHooksLiveTailBytes {
			if _, err := f.Seek(info.Size()-agyHooksLiveTailBytes, io.SeekStart); err == nil {
				// Discard partial leading line after seeking into the middle of the file.
				r := bufio.NewReaderSize(f, 64<<10)
				_, _ = r.ReadBytes('\n')
				return scanAgyHooks(r, afterStep)
			}
		}
	}
	return scanAgyHooks(bufio.NewReaderSize(f, 64<<10), afterStep)
}

func scanAgyHooks(r *bufio.Reader, afterStep int) []agyTranscriptHook {
	seen := make(map[int]struct{})
	var hooks []agyTranscriptHook
	for {
		line, err := r.ReadBytes('\n')
		if len(line) > 0 {
			trimmed := bytes.TrimSpace(line)
			if len(trimmed) > 0 && bytes.Contains(trimmed, []byte(`"SYSTEM_MESSAGE"`)) {
				var row agyTranscriptHookRow
				if json.Unmarshal(trimmed, &row) == nil && row.StepIndex > afterStep {
					if hook, ok := parseAgyHookBlock(row); ok {
						if _, dup := seen[hook.StepIndex]; !dup {
							seen[hook.StepIndex] = struct{}{}
							hooks = append(hooks, hook)
						}
					}
				}
			}
		}
		if err != nil {
			break
		}
	}
	sort.Slice(hooks, func(i, j int) bool { return hooks[i].StepIndex < hooks[j].StepIndex })
	return hooks
}

// mergeAgyHooksIntoTranscript inserts step-sorted AGY transcript hook blocks
// into staging.items in a single output allocation pass and rebuilds staging.toolIndex.
func mergeAgyHooksIntoTranscript(staging *sessionTranscript, hooks []agyTranscriptHook) int {
	if staging == nil || len(hooks) == 0 {
		return 0
	}
	type stepAnchor struct {
		stepIndex int
		origIndex int
	}
	existing := make(map[string]struct{})
	var anchors []stepAnchor
	for i, it := range staging.items {
		if it.Kind == "hook" {
			existing[it.ID] = struct{}{}
		}
		if it.stepIndex > 0 {
			anchors = append(anchors, stepAnchor{stepIndex: it.stepIndex, origIndex: i})
		}
	}
	sort.Slice(anchors, func(i, j int) bool {
		if anchors[i].stepIndex != anchors[j].stepIndex {
			return anchors[i].stepIndex < anchors[j].stepIndex
		}
		return anchors[i].origIndex < anchors[j].origIndex
	})
	prefixMaxOrig := make([]int, len(anchors))
	for i, a := range anchors {
		if i == 0 || a.origIndex > prefixMaxOrig[i-1] {
			prefixMaxOrig[i] = a.origIndex
		} else {
			prefixMaxOrig[i] = prefixMaxOrig[i-1]
		}
	}

	// Sort a local copy only if caller passed unsorted hooks.
	sortedHooks := hooks
	if !sort.SliceIsSorted(hooks, func(i, j int) bool { return hooks[i].StepIndex < hooks[j].StepIndex }) {
		sortedHooks = append([]agyTranscriptHook(nil), hooks...)
		sort.Slice(sortedHooks, func(i, j int) bool { return sortedHooks[i].StepIndex < sortedHooks[j].StepIndex })
	}

	buckets := make([][]sessionItem, len(staging.items)+1)
	maxStep := 0
	insertedCount := 0
	lastBucket := -1
	for _, h := range sortedHooks {
		if h.StepIndex > maxStep {
			maxStep = h.StepIndex
		}
		id := fmt.Sprintf("hook-step-%d", h.StepIndex)
		if _, dup := existing[id]; dup {
			continue
		}
		existing[id] = struct{}{}

		pos := -1
		lowerCount := sort.Search(len(anchors), func(i int) bool { return anchors[i].stepIndex >= h.StepIndex })
		if lowerCount > 0 {
			pos = prefixMaxOrig[lowerCount-1] + 1
		}
		if lastBucket > pos {
			pos = lastBucket
		}
		if pos < 0 {
			pos = len(staging.items)
			for i, it := range staging.items {
				if it.stepIndex > h.StepIndex {
					pos = i
					break
				}
			}
		}

		hookCopy := h.Hook
		buckets[pos] = append(buckets[pos], sessionItem{
			Kind:      "hook",
			ID:        id,
			Hook:      &hookCopy,
			stepIndex: h.StepIndex,
		})
		lastBucket = pos
		insertedCount++
	}

	if insertedCount == 0 {
		return maxStep
	}
	merged := make([]sessionItem, 0, len(staging.items)+insertedCount)
	if staging.toolIndex == nil {
		staging.toolIndex = make(map[string]int)
	} else {
		clear(staging.toolIndex)
	}
	for i, it := range staging.items {
		merged = append(merged, buckets[i]...)
		if it.Kind == "tool" && it.ToolCallID != "" {
			staging.toolIndex[it.ToolCallID] = len(merged)
		}
		merged = append(merged, it)
	}
	merged = append(merged, buckets[len(staging.items)]...)
	staging.items = merged
	return maxStep
}

func (b *Bridge) syncLiveAgyHooks(cfg AgentConfig, key sessionKey, afterStep int, beforeStep int) {
	if cfg.Kind != "agy" {
		return
	}
	hooks := readAgyTranscriptHooksAfter(cfg, key.sessionID, afterStep)
	if len(hooks) == 0 {
		return
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	sess, ok := b.sessions[key]
	if !ok || sess.loading {
		return
	}
	for _, h := range hooks {
		if h.StepIndex <= sess.lastHookStep {
			continue
		}
		if beforeStep > 0 && h.StepIndex >= beforeStep {
			continue
		}
		sess.appendAndBroadcastHookLocked(key, h)
	}
}

func (s *sessionState) appendAndBroadcastHookLocked(key sessionKey, h agyTranscriptHook) {
	id := fmt.Sprintf("hook-step-%d", h.StepIndex)
	for _, it := range s.items {
		if it.Kind == "hook" && it.ID == id {
			if h.StepIndex > s.lastHookStep {
				s.lastHookStep = h.StepIndex
			}
			return
		}
	}
	hookCopy := h.Hook
	item := sessionItem{
		Kind:      "hook",
		ID:        id,
		Hook:      &hookCopy,
		stepIndex: h.StepIndex,
	}
	s.items = append(s.items, item)
	if h.StepIndex > s.lastHookStep {
		s.lastHookStep = h.StepIndex
	}
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		Update    struct {
			SessionUpdate string       `json:"sessionUpdate"`
			ItemID        string       `json:"itemId"`
			Hook          *sessionHook `json:"hook"`
		} `json:"update"`
	}
	params.AgentID = key.agentID
	params.SessionID = key.sessionID
	params.Update.SessionUpdate = "hook"
	params.Update.ItemID = item.ID
	params.Update.Hook = item.Hook
	if raw, wire := encodeNotification("session/update", &params); wire != nil {
		s.publishUpdateLocked(raw, wire)
	}
}
