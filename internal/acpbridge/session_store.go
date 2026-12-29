package acpbridge

import (
	"bytes"
	"cmp"
	"context"
	"crypto/rand"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strconv"
	"strings"
	"time"
)

const (
	defaultSnapshotLimit = 40
	maxSnapshotLimit     = 200
	maxCachedSessions    = 32
	sessionLoadTimeout   = 60 * time.Second
)

type sessionUsage struct {
	Used int64 `json:"used"`
	Size int64 `json:"size"`
}

// sessionTranscript buffers normalized replay items during a server-side
// singleflight session/load so a failed or canceled reload never wipes
// previously committed session state.
type sessionTranscript struct {
	answers          []*answerSource
	ownedDevboxCells map[string]int64
	items            []sessionItem
	toolIndex        map[string]int
	usage            *sessionUsage
	usageRawSize     int64
	usageSeq         uint64
}

// updateSideEffect carries disk-backed enrichment work discovered under b.mu
// so the caller can perform disk I/O after releasing b.mu.
type updateSideEffect struct {
	discardAnswer       bool
	answer              *sessionItem
	immediate           *answerUpdate
	receiptToolCallID   string
	receiptCode         string
	receiptOutput       string
	reconcileModes      jsontext.Value
	reconcileConfigOpts jsontext.Value
	startedByBridge     bool
	effectiveWindow     int64
	refreshRuntime      bool
	title               string
	providerTitle       bool
	scheduleWakeup      *SessionWakeup
	switchProjectCwd    string
}

// sessionHook describes a hook execution (such as an AGY Stop hook block)
// surfaced in an ACP session transcript so WebUI renders it like Codex hooks.
type sessionHook struct {
	Event         string `json:"event"`
	Status        string `json:"status"`
	SourcePath    string `json:"sourcePath,omitempty"`
	Command       string `json:"command,omitempty"`
	StatusMessage string `json:"statusMessage,omitempty"`
	Text          string `json:"text,omitempty"`
	ObservedAt    int64  `json:"observedAt,omitempty"`
}

// sessionItem is a normalized, chunk-collapsed ACP transcript entry cached
// server-side in acpbridge so browsers only fetch paginated tail snapshots.
type sessionItem struct {
	answer      *answerSource
	stepIndex   int
	UI          *answerTail      `json:"ui,omitempty"`
	Generation  uint64           `json:"generation,omitzero"`
	Sequence    uint64           `json:"sequence,omitzero"`
	Streaming   bool             `json:"streaming,omitzero"`
	toolMessage string           // Markdown published by an async message tool.
	Kind        string           `json:"kind"` // "user" | "thought" | "assistant" | "tool" | "hook"
	ID          string           `json:"id"`
	Text        string           `json:"text,omitempty"`
	Images      []jsontext.Value `json:"images,omitempty"`
	Hook        *sessionHook     `json:"hook,omitempty"`
	ToolCallID  string           `json:"toolCallId,omitempty"`
	Name        string           `json:"name,omitempty"`
	Title       string           `json:"title,omitempty"`
	ToolKind    string           `json:"toolKind,omitempty"`
	Status      string           `json:"status,omitempty"`
	RawInput    jsontext.Value   `json:"rawInput,omitzero"`
	RawOutput   jsontext.Value   `json:"rawOutput,omitzero"`
	Content     jsontext.Value   `json:"content,omitzero"`
	Locations   jsontext.Value   `json:"locations,omitzero"`
	Meta        jsontext.Value   `json:"meta,omitzero"`
	MekugiItems jsontext.Value   `json:"mekugiItems,omitzero"`
	MekugiOps   jsontext.Value   `json:"mekugiOps,omitzero"`
	receiptCwd  string
}

type sessionSnapshotResult struct {
	AgentID            string                     `json:"agentId"`
	SessionID          string                     `json:"sessionId"`
	Attached           bool                       `json:"attached"`
	ActiveTurn         bool                       `json:"activeTurn"`
	FollowUpSource     string                     `json:"followUpSource,omitempty"`
	TurnStartedAt      int64                      `json:"turnStartedAt,omitempty"`
	LastActivityAt     int64                      `json:"lastActivityAt,omitempty"`
	TotalItems         int                        `json:"totalItems"`
	StartIndex         int                        `json:"startIndex"`
	HasEarlier         bool                       `json:"hasEarlier"`
	Items              []sessionItem              `json:"items"`
	Title              string                     `json:"title,omitempty"`
	Cwd                string                     `json:"cwd,omitempty"`
	Modes              jsontext.Value             `json:"modes,omitzero"`
	Models             jsontext.Value             `json:"models,omitzero"`
	ConfigOptions      jsontext.Value             `json:"configOptions,omitzero"`
	AvailableCommands  jsontext.Value             `json:"availableCommands,omitzero"`
	Usage              *sessionUsage              `json:"usage,omitempty"`
	RuntimeFlags       []string                   `json:"runtimeFlags,omitempty"`
	Activity           string                     `json:"activity,omitempty"`
	Working            bool                       `json:"working,omitempty"`
	Subagents          []SessionSubagent          `json:"subagents,omitempty"`
	Processes          []SessionProcess           `json:"processes,omitempty"`
	PendingPermissions []PermissionRequestPayload `json:"pendingPermissions"`
	Queued             []QueuedMessage            `json:"queued,omitempty"`
}

func lastReply(items []sessionItem) string {
	for i := len(items) - 1; i >= 0; i-- {
		if items[i].Kind == "user" {
			return ""
		}
		if items[i].Kind == "assistant" && items[i].Text != "" {
			return items[i].Text
		}
	}
	return ""
}

// recordUserPromptLocked appends the user prompt from a live session/prompt
// request into s.items so bridge/session/snapshot immediately includes it
// (ACP agents like agy only emit user_message_chunk during session/load replay).
func (s *sessionState) recordUserPromptLocked(forwardParams jsontext.Value) {
	// Every prompt, including queued and steered input, consumes the prior reply.
	s.followUpSource = ""
	if len(forwardParams) == 0 || forwardParams.Kind() != '{' {
		return
	}
	var req struct {
		Prompt []jsontext.Value `json:"prompt"`
	}
	if json.Unmarshal(forwardParams, &req) != nil || len(req.Prompt) == 0 {
		return
	}
	var textBuf strings.Builder
	var images []jsontext.Value
	for _, block := range req.Prompt {
		text, img := extractContentChunk(block)
		if text != "" {
			if textBuf.Len() > 0 {
				textBuf.WriteString("\n\n")
			}
			textBuf.WriteString(text)
		}
		if len(img) > 0 {
			images = append(images, img)
		}
	}
	if textBuf.Len() == 0 && len(images) == 0 {
		return
	}
	text := textBuf.String()
	if s.title == "" && text != "" {
		clean := strings.Join(strings.Fields(text), " ")
		if runes := []rune(clean); len(runes) > 60 {
			s.title = strings.TrimSpace(string(runes[:60]))
		} else {
			s.title = clean
		}
	}
	s.items = append(s.items, sessionItem{
		Kind:   "user",
		ID:     "acp-user-" + strconv.Itoa(len(s.items)+1),
		Text:   text,
		Images: images,
	})
	s.recordedPromptPending = true
}

// applyUpdateLocked folds a single ACP session/update payload into the
// server-side session cache (or staging buffer during singleflight load).
// Returns enrichedUpdate if reconciled usage was attached for live subscribers,
// and an optional sideEffect for disk-backed enrichment to run outside b.mu.
func (s *sessionState) applyUpdateLocked(
	update jsontext.Value,
	cfg AgentConfig,
	canFetchReceipts bool,
) (enrichedUpdate jsontext.Value, sideEffect *updateSideEffect) {
	if len(update) == 0 || update.Kind() != '{' {
		return nil, nil
	}
	var head struct {
		SessionUpdate string `json:"sessionUpdate"`
	}
	if err := json.Unmarshal(update, &head); err != nil {
		return nil, nil
	}

	itemsPtr := &s.items
	toolIdxPtr := &s.toolIndex
	cells := &s.ownedDevboxCells
	usagePtr := &s.usage
	usageRawSizePtr := &s.usageRawSize
	usageSeqPtr := &s.usageSeq
	if s.loading && s.staging != nil {
		itemsPtr = &s.staging.items
		toolIdxPtr = &s.staging.toolIndex
		cells = &s.staging.ownedDevboxCells
		usagePtr = &s.staging.usage
		usageRawSizePtr = &s.staging.usageRawSize
		usageSeqPtr = &s.staging.usageSeq
	}

	if !(s.loading && s.staging != nil) && head.SessionUpdate != "user_message_chunk" {
		s.recordedPromptPending = false
	}

	switch head.SessionUpdate {
	case "user_message_chunk":
		// If we already recorded this live prompt in handleSessionPrompt, ignore
		// any live echo from the agent so the user message is not duplicated.
		if !(s.loading && s.staging != nil) && s.recordedPromptPending {
			return nil, nil
		}
		var u struct {
			Content jsontext.Value `json:"content"`
		}
		if json.Unmarshal(update, &u) != nil {
			return nil, nil
		}
		text, img := extractContentChunk(u.Content)
		if text == "" && len(img) == 0 {
			return nil, nil
		}
		items := *itemsPtr
		if n := len(items); n > 0 && items[n-1].Kind == "user" {
			items[n-1].Text += text
			if len(img) > 0 {
				items[n-1].Images = append(items[n-1].Images, img)
			}
			return nil, nil
		}
		item := sessionItem{
			Kind: "user",
			ID:   "u-" + strconv.Itoa(len(items)),
			Text: text,
		}
		if len(img) > 0 {
			item.Images = []jsontext.Value{img}
		}
		*itemsPtr = append(items, item)

	case "agent_thought_chunk":
		var u struct {
			Content   jsontext.Value `json:"content"`
			MessageID string         `json:"messageId"`
		}
		if json.Unmarshal(update, &u) != nil {
			return nil, nil
		}
		text, _ := extractContentChunk(u.Content)
		if text == "" {
			return nil, nil
		}
		stepIndex := parseAgyStepID(u.MessageID)
		items := *itemsPtr
		if n := len(items); n > 0 && items[n-1].Kind == "thought" &&
			(stepIndex == 0 || items[n-1].stepIndex == 0 || items[n-1].stepIndex == stepIndex) {
			items[n-1].Text += text
			if items[n-1].stepIndex == 0 && stepIndex > 0 {
				items[n-1].stepIndex = stepIndex
			}
			return nil, nil
		}
		*itemsPtr = append(items, sessionItem{
			Kind:      "thought",
			ID:        "th-" + strconv.Itoa(len(items)),
			Text:      text,
			stepIndex: stepIndex,
		})

	case "hook":
		var u struct {
			ItemID string       `json:"itemId"`
			Hook   *sessionHook `json:"hook"`
		}
		if json.Unmarshal(update, &u) != nil || u.Hook == nil {
			return nil, nil
		}
		items := *itemsPtr
		id := u.ItemID
		if id == "" {
			id = "hook-" + strconv.Itoa(len(items))
		}
		hookCopy := *u.Hook
		for i := len(items) - 1; i >= 0; i-- {
			if items[i].Kind == "hook" && items[i].ID == id {
				items[i].Hook = &hookCopy
				return nil, nil
			}
		}
		*itemsPtr = append(items, sessionItem{
			Kind: "hook",
			ID:   id,
			Hook: &hookCopy,
		})

	case "agent_message_chunk":
		return nil, s.appendAnswerLocked(itemsPtr, update)
	case "tool_call", "tool_call_update":
		var u struct {
			MekugiItems jsontext.Value `json:"mekugiItems"`
			DevboxCell  *struct {
				CellID    string `json:"cellId"`
				StartedMs int64  `json:"startedMs"`
			} `json:"devboxCell"`
			ToolCallID string         `json:"toolCallId"`
			Name       string         `json:"name"`
			Title      string         `json:"title"`
			Kind       string         `json:"kind"`
			Status     string         `json:"status"`
			Args       jsontext.Value `json:"args"`
			RawInput   jsontext.Value `json:"rawInput"`
			RawOutput  jsontext.Value `json:"rawOutput"`
			Content    jsontext.Value `json:"content"`
			Locations  jsontext.Value `json:"locations"`
			Meta       jsontext.Value `json:"_meta"`
		}
		if json.Unmarshal(update, &u) != nil || u.ToolCallID == "" {
			return nil, nil
		}
		if c := u.DevboxCell; cfg.Kind == "gemini" && c != nil && c.CellID != "" && c.StartedMs > 0 {
			if *cells == nil {
				*cells = make(map[string]int64)
			}
			(*cells)[c.CellID] = c.StartedMs
		}
		if *toolIdxPtr == nil {
			*toolIdxPtr = make(map[string]int)
		}
		idx, exists := (*toolIdxPtr)[u.ToolCallID]
		if !exists {
			idx = len(*itemsPtr)
			(*toolIdxPtr)[u.ToolCallID] = idx
			*itemsPtr = append(*itemsPtr, sessionItem{
				Kind:       "tool",
				ID:         "tool:" + u.ToolCallID,
				ToolCallID: u.ToolCallID,
				Status:     "in_progress",
			})
		}
		it := &(*itemsPtr)[idx]
		if u.Name != "" {
			it.Name = u.Name
		}
		if u.Title != "" {
			it.Title = u.Title
		}
		if u.Kind != "" {
			it.ToolKind = u.Kind
		}
		if u.Status != "" {
			it.Status = u.Status
		}
		if len(u.RawInput) > 0 && u.RawInput.Kind() != 'n' {
			it.RawInput = bytes.Clone(u.RawInput)
		} else if len(it.RawInput) == 0 && len(u.Args) > 0 && u.Args.Kind() != 'n' {
			it.RawInput = bytes.Clone(u.Args)
		}
		if cfg.Kind == "gemini" && u.MekugiItems.Kind() == '[' {
			s.attachReceiptLocked(u.ToolCallID, codeModeReceipt{Items: u.MekugiItems})
		}
		if len(it.MekugiItems) == 0 && (u.Title != "" || u.Name != "" || len(u.RawInput) > 0 || len(u.Args) > 0) {
			it.toolMessage = asyncToolMessage(it)
		}
		if len(u.RawOutput) > 0 && u.RawOutput.Kind() != 'n' {
			it.RawOutput = bytes.Clone(u.RawOutput)
		}
		if len(u.Content) > 0 && u.Content.Kind() != 'n' {
			it.Content = bytes.Clone(u.Content)
		}
		if len(u.Locations) > 0 && u.Locations.Kind() != 'n' {
			it.Locations = bytes.Clone(u.Locations)
		}
		if len(u.Meta) > 0 && u.Meta.Kind() != 'n' {
			it.Meta = bytes.Clone(u.Meta)
		}
		var scheduleWakeup *SessionWakeup
		var switchProjectCwd string
		if !s.loading && it.Status == "completed" {
			if _, seen := s.handledSessionTools[u.ToolCallID]; !seen {
				name, args := extractMcpToolCall(it)
				var title string
				switch {
				case name == "schedule_wakeup":
					scheduleWakeup = extractScheduledWakeupEffect(it, args)
				case name == "title" && cfg.Kind == "agy":
					title = extractTitleEffect(it)
				}
				if scheduleWakeup != nil || title != "" {
					if s.handledSessionTools == nil {
						s.handledSessionTools = make(map[string]struct{})
					}
					s.handledSessionTools[u.ToolCallID] = struct{}{}
				}
				if title != "" {
					return nil, &updateSideEffect{title: title}
				}
			}
			switchProjectCwd = s.takeCwdChangeLocked(it)
		}
		shouldRefreshRuntime := isRuntimeRelevantTool(it.Name, it.Title)
		if len(it.MekugiItems) == 0 && len(it.MekugiOps) == 0 && canFetchReceipts {
			if code, ok := receiptSource(it.Name, it.RawInput); ok {
				if outText := extractToolOutputText(it.RawOutput, it.Content); outText != "" {
					return nil, &updateSideEffect{
						receiptToolCallID: u.ToolCallID,
						receiptCode:       code,
						receiptOutput:     outText,
						refreshRuntime:    shouldRefreshRuntime,
						scheduleWakeup:    scheduleWakeup,
						switchProjectCwd:  switchProjectCwd,
					}
				}
			}
		}
		if shouldRefreshRuntime || scheduleWakeup != nil || switchProjectCwd != "" {
			return nil, &updateSideEffect{
				refreshRuntime:   shouldRefreshRuntime,
				scheduleWakeup:   scheduleWakeup,
				switchProjectCwd: switchProjectCwd,
			}
		}

	case "available_commands_update":
		var u struct {
			AvailableCommands jsontext.Value `json:"availableCommands"`
		}
		if json.Unmarshal(update, &u) == nil && len(u.AvailableCommands) > 0 {
			s.availableCommands = bytes.Clone(u.AvailableCommands)
		}

	case "current_mode_update":
		var u struct {
			CurrentModeID string `json:"currentModeId"`
		}
		if json.Unmarshal(update, &u) == nil && u.CurrentModeID != "" {
			s.modes = setCurrentModeID(s.modes, u.CurrentModeID)
			s.configOptions = setModeConfigCurrentValue(s.configOptions, u.CurrentModeID)
		}

	case "config_option_update":
		var u struct {
			ConfigOptions jsontext.Value `json:"configOptions"`
		}
		if json.Unmarshal(update, &u) == nil && len(u.ConfigOptions) > 0 {
			s.configOptions = bytes.Clone(u.ConfigOptions)
			return nil, &updateSideEffect{
				reconcileModes:      bytes.Clone(s.modes),
				reconcileConfigOpts: bytes.Clone(u.ConfigOptions),
				startedByBridge:     s.startedByBridge,
				effectiveWindow:     s.effectiveWindowLocked(),
			}
		}

	case "session_info_update":
		var u struct {
			Title string `json:"title"`
		}
		if json.Unmarshal(update, &u) == nil && strings.TrimSpace(u.Title) != "" {
			s.title = strings.TrimSpace(u.Title)
			if cfg.Kind == "agy" {
				return nil, &updateSideEffect{providerTitle: true}
			}
		}

	case "usage_update":
		var u struct {
			Used int64 `json:"used"`
			Size int64 `json:"size"`
		}
		if json.Unmarshal(update, &u) == nil && u.Size > 0 {
			adapter := adapterForKind(cfg.Kind)
			resolvedSize := adapter.ResolveSessionContextWindow(cfg, s.usageModel, u.Size, u.Used, s.startedByBridge)
			if resolvedSize <= 0 {
				resolvedSize = u.Size
			}
			*usagePtr = &sessionUsage{Used: u.Used, Size: resolvedSize}
			*usageRawSizePtr = u.Size
			*usageSeqPtr++
			if resolvedSize != u.Size {
				if encodedSize, err := json.Marshal(resolvedSize); err == nil {
					if enriched, ok := injectFieldIntoJSONObject(update, "size", encodedSize); ok {
						return enriched, nil
					}
				}
			}
		}
	}

	return nil, nil
}

func extractTitleEffect(item *sessionItem) string {
	var receipt struct {
		Title string `json:"mekugiTitle"`
	}
	output := extractToolOutputText(item.RawOutput, item.Content)
	if json.Unmarshal([]byte(output), &receipt) != nil {
		return ""
	}
	return strings.TrimSpace(receipt.Title)
}

func (s *sessionState) takeCwdChangeLocked(it *sessionItem) string {
	if _, seen := s.handledSwitchTools[it.ToolCallID]; seen || s.loading || it.Status != "completed" {
		return ""
	}
	cwd := it.receiptCwd
	if cwd == "" {
		cwd = extractSwitchProjectCwdEffect(it)
	}
	if cwd != "" {
		if s.handledSwitchTools == nil {
			s.handledSwitchTools = make(map[string]struct{})
		}
		s.handledSwitchTools[it.ToolCallID] = struct{}{}
	}
	return cwd
}

func (s *sessionState) attachReceiptLocked(toolCallID string, rec codeModeReceipt) *sessionItem {
	if toolCallID == "" || rec.empty() {
		return nil
	}
	apply := func(it *sessionItem) {
		if len(rec.Items) > 0 {
			it.MekugiItems = bytes.Clone(rec.Items)
			it.toolMessage, it.receiptCwd = receiptEffects(rec.Items)
		}
		if len(rec.Ops) > 0 {
			it.MekugiOps = bytes.Clone(rec.Ops)
		}
	}
	if s.loading && s.staging != nil {
		if idx, ok := s.staging.toolIndex[toolCallID]; ok && idx >= 0 && idx < len(s.staging.items) {
			apply(&s.staging.items[idx])
		}
		return nil
	}
	if idx, ok := s.toolIndex[toolCallID]; ok && idx >= 0 && idx < len(s.items) {
		apply(&s.items[idx])
		return &s.items[idx]
	}
	return nil
}

func (s *sessionState) effectiveWindowLocked() int64 {
	if s.usage != nil && s.usage.Size > 0 {
		return s.usage.Size
	}
	return 0
}

func extractContentChunk(raw jsontext.Value) (text string, image jsontext.Value) {
	if len(raw) == 0 || raw.Kind() != '{' {
		return "", nil
	}
	var block struct {
		Type     string `json:"type"`
		Text     string `json:"text"`
		Data     string `json:"data"`
		MimeType string `json:"mimeType"`
		URI      string `json:"uri"`
	}
	if err := json.Unmarshal(raw, &block); err != nil {
		return "", nil
	}
	switch block.Type {
	case "text":
		return block.Text, nil
	case "image":
		if block.Data == "" && block.URI == "" {
			return "", nil
		}
		imgObj := map[string]string{
			"mimeType": block.MimeType,
		}
		if imgObj["mimeType"] == "" {
			imgObj["mimeType"] = "image/png"
		}
		if block.Data != "" {
			imgObj["data"] = block.Data
		}
		if block.URI != "" {
			imgObj["uri"] = block.URI
		}
		encoded, err := json.Marshal(imgObj)
		if err != nil {
			return "", nil
		}
		return "", jsontext.Value(encoded)
	default:
		return "", nil
	}
}

func injectFieldIntoJSONObject(raw jsontext.Value, key string, val jsontext.Value) (jsontext.Value, bool) {
	if len(raw) == 0 || raw.Kind() != '{' {
		return nil, false
	}
	var m map[string]jsontext.Value
	if err := json.Unmarshal(raw, &m); err != nil {
		return nil, false
	}
	m[key] = bytes.Clone(val)
	out, err := json.Marshal(m)
	if err != nil {
		return nil, false
	}
	return jsontext.Value(out), true
}

func setCurrentModeID(rawModes jsontext.Value, modeID string) jsontext.Value {
	if len(rawModes) == 0 || rawModes.Kind() != '{' {
		encoded, _ := json.Marshal(map[string]any{"currentModeId": modeID})
		return jsontext.Value(encoded)
	}
	if encodedID, err := json.Marshal(modeID); err == nil {
		if updated, ok := injectFieldIntoJSONObject(rawModes, "currentModeId", encodedID); ok {
			return updated
		}
	}
	return rawModes
}

func setModeConfigCurrentValue(rawOpts jsontext.Value, modeID string) jsontext.Value {
	if len(rawOpts) == 0 || rawOpts.Kind() != '[' {
		return rawOpts
	}
	var opts []map[string]jsontext.Value
	if err := json.Unmarshal(rawOpts, &opts); err != nil {
		return rawOpts
	}
	changed := false
	for _, opt := range opts {
		var id, category string
		_ = json.Unmarshal(opt["id"], &id)
		_ = json.Unmarshal(opt["category"], &category)
		if id == "mode" || category == "mode" {
			if encoded, err := json.Marshal(modeID); err == nil {
				opt["currentValue"] = encoded
				changed = true
			}
		}
	}
	if !changed {
		return rawOpts
	}
	if out, err := json.Marshal(opts); err == nil {
		return jsontext.Value(out)
	}
	return rawOpts
}

func (b *Bridge) handleSessionSnapshot(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
		Cwd       string `json:"cwd,omitempty"`
		Limit     int    `json:"limit,omitempty"`
		Before    *int   `json:"before,omitempty"`
		Refresh   bool   `json:"refresh,omitempty"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" {
		b.sendError(client, msg.ID, -32602, "agentId and sessionId are required")
		return
	}
	agent, ok := b.agents[params.AgentID]
	if !ok {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
		return
	}
	limit := params.Limit
	if limit <= 0 {
		limit = defaultSnapshotLimit
	}
	if limit > maxSnapshotLimit {
		limit = maxSnapshotLimit
	}

	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}
	cwd := params.Cwd
	b.mu.Lock()
	if override := b.sessionOverrides[key].Cwd; override != "" {
		cwd = override
	}
	b.mu.Unlock()
	if cwd == "" {
		cwd = agent.cfg.DefaultCwd
	}

	needLoad := params.Before == nil
	if !needLoad {
		b.mu.Lock()
		if sess, ok := b.sessions[key]; !ok || !sess.loaded {
			needLoad = true
		}
		b.mu.Unlock()
	}
	if needLoad {
		if err := b.ensureSessionLoaded(client.ctx, agent, params.SessionID, cwd, params.Refresh); err != nil {
			if client.ctx.Err() == nil && len(msg.ID) > 0 {
				b.sendError(client, msg.ID, -32000, err.Error())
			}
			return
		}
	}

	var runtimePayload SessionRuntimePayload
	var runtimeJSON []byte
	if params.Before == nil {
		runtimePayload = b.collectSessionRuntime(client.ctx, agent.cfg, params.SessionID, cwd)
		runtimeJSON, _ = json.Marshal(&runtimePayload, json.Deterministic(true))
	}

	b.mu.Lock()
	sess := b.getOrCreateSessionLocked(key)
	if override := b.sessionOverrides[key].Cwd; override != "" {
		sess.cwd = override
	} else if cwd != "" && sess.cwd == "" {
		sess.cwd = cwd
	}
	if params.Before == nil {
		sess.subscribers[client] = struct{}{}
		sess.lastRuntimeJSON = bytes.Clone(runtimeJSON)
	}
	sess.lastAccessed = time.Now()

	total := len(sess.items)
	end := total
	if params.Before != nil {
		end = *params.Before
		if end < 0 {
			end = 0
		}
		if end > total {
			end = total
		}
	}
	start := end - limit
	if start < 0 {
		start = 0
	}
	page := make([]sessionItem, end-start)
	copy(page, sess.items[start:end])

	perms := sess.pendingPermissionPayloadsLocked()

	var usageCopy *sessionUsage
	if sess.usage != nil {
		u := *sess.usage
		usageCopy = &u
	}
	var flagsCopy []string
	if len(sess.runtimeFlags) > 0 {
		flagsCopy = append([]string(nil), sess.runtimeFlags...)
	}

	var turnStartedAt, lastActivityAt int64
	if sess.activeTurn && !sess.turnStartedAt.IsZero() {
		turnStartedAt = sess.turnStartedAt.UnixMilli()
	}
	if !sess.lastActivityAt.IsZero() {
		lastActivityAt = sess.lastActivityAt.UnixMilli()
	}
	res := sessionSnapshotResult{
		AgentID:            params.AgentID,
		SessionID:          params.SessionID,
		Attached:           true,
		ActiveTurn:         sess.activeTurn,
		FollowUpSource:     sess.followUpSource,
		TurnStartedAt:      turnStartedAt,
		LastActivityAt:     lastActivityAt,
		TotalItems:         total,
		StartIndex:         start,
		HasEarlier:         start > 0,
		Items:              page,
		Title:              cmp.Or(b.sessionOverrides[key].Title, sess.title),
		Cwd:                sess.cwd,
		Modes:              bytes.Clone(sess.modes),
		Models:             bytes.Clone(sess.models),
		ConfigOptions:      bytes.Clone(sess.configOptions),
		AvailableCommands:  bytes.Clone(sess.availableCommands),
		Usage:              usageCopy,
		RuntimeFlags:       flagsCopy,
		Activity:           runtimePayload.Activity,
		Working:            runtimePayload.Working,
		Subagents:          runtimePayload.Subagents,
		Processes:          runtimePayload.Processes,
		PendingPermissions: perms,
		Queued:             sess.cloneQueuedLocked(),
	}
	b.sendResult(client, msg.ID, &res)
	b.mu.Unlock()
}

// waitForSessionLoadLocked waits for any in-flight server-side session/load
// on key to finish before starting a live prompt turn, preventing the load's
// staging commit from overwriting the recorded user prompt or swallowing live
// updates. Caller holds b.mu; b.mu is held on return.
func (b *Bridge) waitForSessionLoadLocked(ctx context.Context, key sessionKey) error {
	for {
		sess := b.sessions[key]
		if sess == nil || !sess.loading || sess.loadWaitCh == nil {
			return nil
		}
		waitCh := sess.loadWaitCh
		b.mu.Unlock()
		select {
		case <-waitCh:
			b.mu.Lock()
		case <-ctx.Done():
			b.mu.Lock()
			return ctx.Err()
		}
	}
}

// ensureSessionLoaded performs a singleflight server-side session/load against
// the agent's local stdio pipe, folding replay updates in memory rather than
// flooding any client WebSocket.
func (b *Bridge) ensureSessionLoaded(
	ctx context.Context,
	agent *agentProcess,
	sessionID string,
	cwd string,
	forceRefresh bool,
) error {
	key := sessionKey{agentID: agent.cfg.ID, sessionID: sessionID}
	b.mu.Lock()
	if override := b.sessionOverrides[key].Cwd; override != "" {
		cwd = override
	}
	b.mu.Unlock()
	adapter := adapterForKind(agent.cfg.Kind)
	extMod, hasExtMod := adapter.ExternalModTime(agent.cfg, sessionID)

	for {
		b.mu.Lock()
		sess := b.getOrCreateSessionLocked(key)
		if sess.loading && sess.loadWaitCh != nil {
			waitCh := sess.loadWaitCh
			b.mu.Unlock()
			select {
			case <-waitCh:
				b.mu.Lock()
				loadErr := sess.loadErr
				loaded := sess.loaded
				b.mu.Unlock()
				if loadErr != nil {
					return loadErr
				}
				if loaded {
					return nil
				}
				continue
			case <-ctx.Done():
				return ctx.Err()
			}
		}

		staleExternal := !sess.activeTurn && (adapter.AlwaysReloadWhenIdle() || (hasExtMod && !extMod.Equal(sess.externalModTime)))
		if sess.loaded && !forceRefresh && !staleExternal {
			b.mu.Unlock()
			return nil
		}
		if sess.activeTurn && sess.loaded {
			// Active turn is already streaming live into sess; don't disturb it.
			b.mu.Unlock()
			return nil
		}

		sess.loading = true
		sess.loadErr = nil
		waitCh := make(chan struct{})
		sess.loadWaitCh = waitCh
		staging := &sessionTranscript{}
		sess.staging = staging
		startedByBridge := sess.startedByBridge || b.isSessionManagedLocked(key)
		sess.startedByBridge = startedByBridge
		b.mu.Unlock()

		// Run the shared load on b.ctx with a bounded timeout so one caller's
		// disconnect never aborts an in-flight load for other waiting clients
		// or wipes previously committed session items.
		b.turnWG.Add(1)
		go func() {
			defer b.turnWG.Done()
			loadCtx, cancel := context.WithTimeout(b.ctx, sessionLoadTimeout)
			defer cancel()

			loadErr := b.runServerSideSessionLoad(loadCtx, agent, sess, staging, sessionID, cwd, startedByBridge, extMod, hasExtMod)

			b.mu.Lock()
			sess.loading = false
			sess.loadErr = loadErr
			sess.staging = nil
			if loadErr == nil {
				sess.loaded = true
				sess.lastAccessed = time.Now()
			}
			sess.loadWaitCh = nil
			close(waitCh)
			if loadErr == nil {
				b.evictIdleSessionsLocked()
			}
			b.mu.Unlock()
		}()

		select {
		case <-waitCh:
			b.mu.Lock()
			loadErr := sess.loadErr
			b.mu.Unlock()
			return loadErr
		case <-ctx.Done():
			return ctx.Err()
		}
	}
}

func (b *Bridge) runServerSideSessionLoad(
	ctx context.Context,
	agent *agentProcess,
	sess *sessionState,
	staging *sessionTranscript,
	sessionID string,
	cwd string,
	startedByBridge bool,
	extMod time.Time,
	hasExtMod bool,
) error {
	proc, err := agent.ensureProcess(ctx, false)
	if err != nil {
		return fmt.Errorf("agent %q unavailable: %w", agent.cfg.ID, err)
	}
	paramMap := make(map[string]jsontext.Value, 3)
	if enc, mErr := json.Marshal(sessionID); mErr == nil {
		paramMap["sessionId"] = enc
	}
	if enc, mErr := json.Marshal(cwd); mErr == nil {
		paramMap["cwd"] = enc
	}
	paramMap["mcpServers"] = jsontext.Value(`[]`)
	if err := mergeSessionParams(ctx, paramMap, agent.cfg, false, b.environmentFactsBin); err != nil {
		return err
	}
	enriched, err := json.Marshal(paramMap)
	if err != nil {
		return err
	}

	reply, err := proc.call(ctx, "session/load", jsontext.Value(enriched))
	if err != nil {
		return err
	}
	if reply.Error != nil {
		return fmt.Errorf("session/load: %s", reply.Error.Message)
	}

	adapter := adapterForKind(agent.cfg.Kind)
	var fields struct {
		Modes         jsontext.Value `json:"modes"`
		Models        jsontext.Value `json:"models"`
		ConfigOptions jsontext.Value `json:"configOptions"`
	}
	_ = json.Unmarshal(reply.Result, &fields)

	// Extract current model ID for context-window resolution.
	var modelID string
	if len(fields.Models) > 0 {
		var m struct {
			CurrentModelID string `json:"currentModelId"`
		}
		if json.Unmarshal(fields.Models, &m) == nil {
			modelID = m.CurrentModelID
		}
	}

	var agyHooks []agyTranscriptHook
	if agent.cfg.Kind == "agy" {
		agyHooks = readAgyTranscriptHooks(agent.cfg, sessionID)
	}

	b.mu.Lock()
	b.finishHistoryLocked(staging)
	maxAgyHookStep := mergeAgyHooksIntoTranscript(staging, agyHooks)
	var stagedUsage *sessionUsage
	var stagedRawSize int64
	if staging.usageSeq > 0 && staging.usage != nil {
		u := *staging.usage
		stagedUsage = &u
		stagedRawSize = staging.usageRawSize
	}
	b.mu.Unlock()

	var finalUsage *sessionUsage
	if stagedUsage != nil {
		rawSize := stagedRawSize
		if rawSize <= 0 {
			rawSize = stagedUsage.Size
		}
		stagedUsage.Size = adapter.ResolveSessionContextWindow(agent.cfg, modelID, rawSize, stagedUsage.Used, startedByBridge)
		finalUsage = stagedUsage
	} else if used, recModel, ok := adapter.RecoverLoadedUsage(agent.cfg, sessionID); ok && used > 0 {
		if recModel != "" {
			modelID = recModel
		}
		window := adapter.ResolveSessionContextWindow(agent.cfg, modelID, 0, used, startedByBridge)
		if window > 0 {
			finalUsage = &sessionUsage{Used: used, Size: window}
		}
	}

	effectiveWindow := int64(0)
	if finalUsage != nil && finalUsage.Size > 0 {
		effectiveWindow = finalUsage.Size
	} else {
		effectiveWindow = adapter.ResolveSessionContextWindow(agent.cfg, modelID, 0, 0, startedByBridge)
	}

	// Reconcile settings.json / runtime flags outside b.mu.
	reconciledModes, reconciledOpts, flags := adapter.ReconcileSessionState(
		agent.cfg,
		fields.Modes,
		fields.ConfigOptions,
		startedByBridge,
		effectiveWindow,
	)

	b.mu.Lock()
	// Never clobber an active turn's live transcript items if a turn started
	// while this load was in flight.
	if !sess.activeTurn {
		// Gemini replays on every idle attach. Keep other clients' source valid
		// across a replay of the same reply, but not a different transcript tail.
		if len(staging.items) != len(sess.items) || lastReply(staging.items) != lastReply(sess.items) {
			sess.followUpSource = ""
			if lastReply(staging.items) != "" {
				sess.followUpSource = rand.Text()
			}
		}
		sess.items = staging.items
		sess.toolIndex = staging.toolIndex
		sess.ownedDevboxCells = staging.ownedDevboxCells
		if maxAgyHookStep > sess.lastHookStep {
			sess.lastHookStep = maxAgyHookStep
		}
	}
	sess.usage = finalUsage
	sess.usageRawSize = stagedRawSize
	if finalUsage != nil {
		sess.usageSeq++
	}
	if len(fields.Models) > 0 {
		sess.models = bytes.Clone(fields.Models)
	}
	if modelID != "" {
		sess.usageModel = modelID
	}
	if len(reconciledModes) > 0 {
		sess.modes = bytes.Clone(reconciledModes)
	}
	if len(reconciledOpts) > 0 {
		sess.configOptions = bytes.Clone(reconciledOpts)
	}
	sess.runtimeFlags = flags
	if hasExtMod {
		sess.externalModTime = extMod
	}
	b.mu.Unlock()

	if catalog := buildReconciledCatalog(agent.cfg, reply.Result); len(catalog) > 0 {
		agent.setCatalog(catalog)
	}
	return nil
}

func (b *Bridge) evictIdleSessionsLocked() {
	if len(b.sessions) <= maxCachedSessions {
		return
	}
	var oldestKey sessionKey
	var oldestTime time.Time
	found := false
	for k, s := range b.sessions {
		if len(s.subscribers) > 0 || s.activeTurn || s.loading || len(s.pendingPerms) > 0 || len(s.queued) > 0 {
			continue
		}
		if !found || s.lastAccessed.Before(oldestTime) {
			oldestKey = k
			oldestTime = s.lastAccessed
			found = true
		}
	}
	if found {
		delete(b.sessions, oldestKey)
	}
}

func buildReconciledCatalog(cfg AgentConfig, rawSessionResult jsontext.Value) jsontext.Value {
	if len(rawSessionResult) == 0 || rawSessionResult.Kind() != '{' {
		return nil
	}
	var fields map[string]jsontext.Value
	if err := json.Unmarshal(rawSessionResult, &fields); err != nil {
		return nil
	}
	adapter := adapterForKind(cfg.Kind)
	effectiveWindow := adapter.ResolveSessionContextWindow(cfg, "", 0, 0, true)
	reconciledModes, reconciledOpts, flags := adapter.ReconcileSessionState(
		cfg,
		fields["modes"],
		fields["configOptions"],
		true,
		effectiveWindow,
	)
	out := make(map[string]jsontext.Value)
	if v, ok := fields["models"]; ok && len(v) > 0 && v.Kind() != 'n' {
		out["models"] = v
	}
	if len(reconciledModes) > 0 && reconciledModes.Kind() != 'n' {
		out["modes"] = reconciledModes
	}
	if len(reconciledOpts) > 0 && reconciledOpts.Kind() != 'n' {
		out["configOptions"] = reconciledOpts
	}
	if len(flags) > 0 {
		if encoded, err := json.Marshal(flags); err == nil {
			out["runtimeFlags"] = encoded
		}
	}
	if len(out) == 0 {
		return nil
	}
	encoded, err := json.Marshal(out)
	if err != nil {
		return nil
	}
	return jsontext.Value(encoded)
}

func reconcileSessionResultPayload(cfg AgentConfig, raw jsontext.Value, startedByBridge bool, effectiveWindow int64) jsontext.Value {
	if len(raw) == 0 || raw.Kind() != '{' {
		return raw
	}
	var fields map[string]jsontext.Value
	if err := json.Unmarshal(raw, &fields); err != nil {
		return raw
	}
	adapter := adapterForKind(cfg.Kind)
	reconciledModes, reconciledOpts, flags := adapter.ReconcileSessionState(
		cfg,
		fields["modes"],
		fields["configOptions"],
		startedByBridge,
		effectiveWindow,
	)
	if len(reconciledModes) > 0 {
		fields["modes"] = reconciledModes
	}
	if len(reconciledOpts) > 0 {
		fields["configOptions"] = reconciledOpts
	}
	if len(flags) > 0 {
		if encoded, err := json.Marshal(flags); err == nil {
			fields["runtimeFlags"] = encoded
		}
	}
	if out, err := json.Marshal(fields); err == nil {
		return jsontext.Value(out)
	}
	return raw
}
