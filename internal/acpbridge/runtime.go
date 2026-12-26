package acpbridge

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
	"time"
)

const (
	runtimePollInterval    = 2 * time.Second
	runtimeHTTPTimeout     = 1500 * time.Millisecond
	maxSubagentFiles       = 64
	maxSubagentFileBytes   = 64 << 10
	agyActivityTailBytes   = 128 << 10
	agyActiveGenericWindow = 90 * time.Second
)

// SessionSubagent represents a child subagent spawned by an ACP session.
type SessionSubagent struct {
	ID           string `json:"id"`
	Name         string `json:"name"`
	Label        string `json:"label"`
	Role         string `json:"role,omitempty"`
	State        string `json:"state"` // "working" | "waiting" | "done" | "error" | "idle"
	Activity     string `json:"activity,omitempty"`
	Context      *int64 `json:"context,omitempty"`
	Window       *int64 `json:"window,omitempty"`
	LastResponse *int64 `json:"lastResponse,omitempty"`
}

// SessionProcess represents an active background/running process belonging to
// an ACP session.
type SessionProcess struct {
	ProcessID    string `json:"processId"`
	MCPSessionID string `json:"mcpSessionId,omitempty"`
	Command      string `json:"command"`
	Workdir      string `json:"workdir,omitempty"`
	Stoppable    bool   `json:"stoppable,omitempty"`
}

// SessionRuntimePayload carries live subagent roster, out-of-turn activity, and
// active processes for an attached ACP session.
type SessionRuntimePayload struct {
	AgentID   string            `json:"agentId"`
	SessionID string            `json:"sessionId"`
	Activity  string            `json:"activity,omitempty"`
	Working   bool              `json:"working,omitempty"`
	Subagents []SessionSubagent `json:"subagents,omitempty"`
	Processes []SessionProcess  `json:"processes,omitempty"`
}

type agySubagentFile struct {
	ConversationID string `json:"conversationId"`
	Descriptor     struct {
		TypeName string `json:"typeName"`
		Role     string `json:"role"`
	} `json:"subagentDescriptor"`
	State          string `json:"state"`
	SpawnStepIndex int    `json:"spawnStepIndex"`
}

type agyTranscriptTailLine struct {
	StepIndex       int    `json:"step_index"`
	Type            string `json:"type"`
	Status          string `json:"status"`
	CreatedAt       string `json:"created_at"`
	Model           string `json:"model"`
	InputTokens     int64  `json:"input_tokens"`
	CacheReadTokens int64  `json:"cache_read_tokens"`
	OutputTokens    int64  `json:"output_tokens"`
	Content         string `json:"content"`
	ToolCalls       []struct {
		Name string         `json:"name"`
		Args jsontext.Value `json:"args"`
	} `json:"tool_calls"`
}

var (
	reAgyTaskStarted  = regexp.MustCompile(`task id:\s*[^\s/]+/(task-\d+)`)
	reAgyTaskFinished = regexp.MustCompile(`Task id "[^"]*/(task-\d+)" (?:finished|was canceled)`)
)

func (b *Bridge) collectSessionRuntime(ctx context.Context, cfg AgentConfig, sessionID, cwd string) SessionRuntimePayload {
	payload := SessionRuntimePayload{
		AgentID:   cfg.ID,
		SessionID: sessionID,
	}

	// Gemini invokes Devbox, not the connector's built-in Code Mode MCP.
	// Only a chat-scoped yield receipt establishes ownership. A matching
	// workspace or overlapping turn cannot identify the originating chat.
	if cfg.Kind == "gemini" {
		live := readLocalDevboxActiveCells()
		b.mu.Lock()
		if sess := b.sessions[sessionKey{agentID: cfg.ID, sessionID: sessionID}]; sess != nil {
			for _, cell := range live {
				if cell.startedMs > 0 && sess.ownedDevboxCells[cell.proc.ProcessID] == cell.startedMs {
					payload.Processes = append(payload.Processes, cell.proc)
				}
			}
		}
		b.mu.Unlock()
		return payload
	}

	procs := b.fetchCodeModeMCPProcesses(ctx, sessionID, cwd)

	// For agy sessions, discover persisted subagents and external activity/tasks.
	if cfg.Kind == "agy" {
		subs := discoverAgySubagents(cfg, sessionID)
		if len(subs) > 0 {
			payload.Subagents = subs
		}
		var suppressBefore time.Time
		b.mu.Lock()
		if sess, ok := b.sessions[sessionKey{agentID: cfg.ID, sessionID: sessionID}]; ok && !sess.activeTurn {
			suppressBefore = sess.lastTurnEndedAt
		}
		b.mu.Unlock()
		extWorking, extActivity, extTasks := inspectAgyMainTranscript(cfg, sessionID, suppressBefore)
		if extWorking {
			payload.Working = true
			payload.Activity = extActivity
		}
		if len(extTasks) > 0 {
			procs = append(procs, extTasks...)
		}
	}

	if len(procs) > 0 {
		payload.Processes = procs
	}
	return payload
}

func (b *Bridge) codeModeMCPBaseURL() string {
	base := strings.TrimRight(strings.TrimSpace(b.figureUpstreamURL), "/")
	if base == "" {
		return ""
	}
	return strings.TrimSuffix(base, "/mcp")
}

func (b *Bridge) fetchCodeModeMCPProcesses(ctx context.Context, sessionID, cwd string) []SessionProcess {
	base := b.codeModeMCPBaseURL()
	if base == "" {
		return nil
	}
	reqCtx, cancel := context.WithTimeout(ctx, runtimeHTTPTimeout)
	defer cancel()

	req, err := http.NewRequestWithContext(reqCtx, http.MethodGet, base+"/processes", nil)
	if err != nil {
		return nil
	}
	if b.figureUpstreamToken != "" {
		req.Header.Set("Authorization", "Bearer "+b.figureUpstreamToken)
	}
	resp, err := b.httpClient.Do(req)
	if err != nil {
		return nil
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return nil
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 512<<10))
	if err != nil {
		return nil
	}
	var parsed struct {
		Processes []struct {
			MCPSessionID string `json:"mcpSessionId"`
			ACPSessionID string `json:"acpSessionId"`
			ProcessID    string `json:"processId"`
			Command      string `json:"command"`
			Workdir      string `json:"workdir"`
		} `json:"processes"`
	}
	if err := json.Unmarshal(body, &parsed); err != nil {
		return nil
	}
	cleanCwd := filepath.Clean(cwd)
	out := make([]SessionProcess, 0, len(parsed.Processes))
	for _, p := range parsed.Processes {
		if p.ProcessID == "" || p.MCPSessionID == "" {
			continue
		}
		if p.ACPSessionID != "" {
			if p.ACPSessionID != sessionID {
				continue
			}
		} else if cwd != "" && p.Workdir != "" && filepath.Clean(p.Workdir) != cleanCwd {
			continue
		}
		out = append(out, SessionProcess{
			ProcessID:    p.ProcessID,
			MCPSessionID: p.MCPSessionID,
			Command:      p.Command,
			Workdir:      p.Workdir,
			Stoppable:    true,
		})
	}
	return out
}

func (b *Bridge) handleProcessStop(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID      string `json:"agentId"`
		SessionID    string `json:"sessionId"`
		MCPSessionID string `json:"mcpSessionId"`
		ProcessID    string `json:"processId"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil ||
		params.MCPSessionID == "" || params.ProcessID == "" ||
		strings.ContainsAny(params.MCPSessionID, `/\`) || strings.Contains(params.MCPSessionID, "..") ||
		strings.ContainsAny(params.ProcessID, `/\`) || strings.Contains(params.ProcessID, "..") {
		b.sendError(client, msg.ID, -32602, "valid mcpSessionId and processId are required")
		return
	}
	agent := b.agents[params.AgentID]
	if params.MCPSessionID == "devbox" || (agent != nil && agent.cfg.Kind == "gemini") {
		if agent == nil || agent.cfg.Kind != "gemini" || params.SessionID == "" || params.MCPSessionID != "devbox" {
			b.sendError(client, msg.ID, -32602, "a Gemini session and Devbox cell are required")
			return
		}
		current := b.collectSessionRuntime(client.ctx, agent.cfg, params.SessionID, agent.cfg.DefaultCwd)
		if !slices.ContainsFunc(current.Processes, func(p SessionProcess) bool {
			return p.Stoppable && p.ProcessID == params.ProcessID
		}) {
			b.sendError(client, msg.ID, -32602, "no matching stoppable cell in this session")
			return
		}
		stopped, err := stopLocalDevboxCell(params.ProcessID)
		if err != nil {
			b.sendError(client, msg.ID, -32000, fmt.Sprintf("stop devbox process failed: %v", err))
			return
		}
		b.sendResult(client, msg.ID, map[string]any{"stopped": stopped})
		b.refreshAndPushRuntime(b.ctx, agent.cfg, params.SessionID, agent.cfg.DefaultCwd)
		return
	}
	base := b.codeModeMCPBaseURL()
	if base == "" {
		b.sendError(client, msg.ID, -32000, "built-in Code Mode MCP process control unavailable")
		return
	}
	reqCtx, cancel := context.WithTimeout(client.ctx, 5*time.Second)
	defer cancel()
	stopURL := base + "/processes/" + url.PathEscape(params.MCPSessionID) + "/" + url.PathEscape(params.ProcessID) + "/stop"
	req, err := http.NewRequestWithContext(reqCtx, http.MethodPost, stopURL, nil)
	if err != nil {
		b.sendError(client, msg.ID, -32000, err.Error())
		return
	}
	if b.figureUpstreamToken != "" {
		req.Header.Set("Authorization", "Bearer "+b.figureUpstreamToken)
	}
	resp, err := b.httpClient.Do(req)
	if err != nil {
		b.sendError(client, msg.ID, -32000, fmt.Sprintf("stop process failed: %v", err))
		return
	}
	defer func() { _ = resp.Body.Close() }()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	if resp.StatusCode != http.StatusOK && resp.StatusCode != http.StatusNotFound {
		b.sendError(client, msg.ID, -32000, fmt.Sprintf("stop process returned HTTP %d", resp.StatusCode))
		return
	}

	b.sendResult(client, msg.ID, map[string]any{"stopped": resp.StatusCode == http.StatusOK})
	if params.AgentID != "" && params.SessionID != "" {
		if ap, ok := b.agents[params.AgentID]; ok {
			b.refreshAndPushRuntime(b.ctx, ap.cfg, params.SessionID, ap.cfg.DefaultCwd)
		}
	}
}

func (b *Bridge) runRuntimePoller() {
	ticker := time.NewTicker(runtimePollInterval)
	defer ticker.Stop()
	for {
		select {
		case <-b.ctx.Done():
			return
		case <-ticker.C:
			type pollTarget struct {
				cfg       AgentConfig
				sessionID string
				cwd       string
			}
			var targets []pollTarget
			b.mu.Lock()
			for key, sess := range b.sessions {
				if len(sess.subscribers) == 0 {
					continue
				}
				ap, ok := b.agents[key.agentID]
				if !ok {
					continue
				}
				cwd := sess.cwd
				if cwd == "" {
					cwd = ap.cfg.DefaultCwd
				}
				targets = append(targets, pollTarget{
					cfg:       ap.cfg,
					sessionID: key.sessionID,
					cwd:       cwd,
				})
			}
			b.mu.Unlock()

			for _, t := range targets {
				if b.ctx.Err() != nil {
					return
				}
				b.refreshAndPushRuntime(b.ctx, t.cfg, t.sessionID, t.cwd)
			}
		}
	}
}

func isRuntimeRelevantTool(name, title string) bool {
	for _, s := range []string{strings.ToLower(name), strings.ToLower(title)} {
		if s == "" {
			continue
		}
		if strings.Contains(s, "subagent") ||
			strings.Contains(s, "send_message") ||
			strings.Contains(s, "run_command") ||
			strings.Contains(s, "manage_task") ||
			strings.Contains(s, "code-mode") ||
			strings.Contains(s, "exec") ||
			strings.Contains(s, "wait") {
			return true
		}
	}
	return false
}

func (b *Bridge) scheduleRuntimeRefresh(cfg AgentConfig, sessionID, cwd string) {
	key := sessionKey{agentID: cfg.ID, sessionID: sessionID}
	b.mu.Lock()
	sess, ok := b.sessions[key]
	if !ok || len(sess.subscribers) == 0 || sess.runtimeRefreshPending {
		b.mu.Unlock()
		return
	}
	sess.runtimeRefreshPending = true
	b.mu.Unlock()

	b.turnWG.Add(1)
	go func() {
		defer b.turnWG.Done()
		defer func() {
			b.mu.Lock()
			if s, ok := b.sessions[key]; ok {
				s.runtimeRefreshPending = false
			}
			b.mu.Unlock()
		}()
		b.refreshAndPushRuntime(b.ctx, cfg, sessionID, cwd)
	}()
}

func (b *Bridge) refreshAndPushRuntime(ctx context.Context, cfg AgentConfig, sessionID, cwd string) {
	payload := b.collectSessionRuntime(ctx, cfg, sessionID, cwd)
	encoded, err := json.Marshal(&payload, json.Deterministic(true))
	if err != nil {
		return
	}
	wireMsg, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		Method:  "bridge/session/runtime",
		Params:  encoded,
	})
	if err != nil {
		return
	}

	key := sessionKey{agentID: cfg.ID, sessionID: sessionID}
	b.mu.Lock()
	sess, ok := b.sessions[key]
	if !ok || len(sess.subscribers) == 0 {
		b.mu.Unlock()
		return
	}
	if bytes.Equal(sess.lastRuntimeJSON, encoded) {
		b.mu.Unlock()
		return
	}
	sess.lastRuntimeJSON = bytes.Clone(encoded)
	for client := range sess.subscribers {
		client.trySend(wireMsg)
	}
	b.mu.Unlock()
}

func discoverAgySubagents(cfg AgentConfig, sessionID string) []SessionSubagent {
	if sessionID == "" || strings.ContainsAny(sessionID, `/\`) || strings.Contains(sessionID, "..") {
		return nil
	}
	dataDir, ok := resolveAgyDataDir(cfg)
	if !ok {
		return nil
	}
	subDir := filepath.Join(dataDir, "brain", sessionID, ".system_generated", "subagents")
	entries, err := os.ReadDir(subDir)
	if err != nil || len(entries) == 0 {
		return nil
	}

	type parsedSub struct {
		spawnStep int
		sub       SessionSubagent
	}
	parsed := make([]parsedSub, 0, min(len(entries), maxSubagentFiles))
	usedNames := make(map[string]int)

	for _, entry := range entries {
		if len(parsed) >= maxSubagentFiles {
			break
		}
		if entry.IsDir() || !strings.HasSuffix(entry.Name(), ".json") {
			continue
		}
		fullPath := filepath.Join(subDir, entry.Name())
		info, err := os.Lstat(fullPath)
		if err != nil || !info.Mode().IsRegular() || info.Size() <= 0 || info.Size() > maxSubagentFileBytes {
			continue
		}
		raw, err := os.ReadFile(fullPath)
		if err != nil {
			continue
		}
		var sf agySubagentFile
		if err := json.Unmarshal(raw, &sf); err != nil || sf.ConversationID == "" {
			continue
		}
		if strings.ContainsAny(sf.ConversationID, `/\`) || strings.Contains(sf.ConversationID, "..") {
			continue
		}

		label := strings.TrimSpace(sf.Descriptor.Role)
		if label == "" {
			label = strings.TrimSpace(sf.Descriptor.TypeName)
		}
		if label == "" {
			label = sf.ConversationID[:min(8, len(sf.ConversationID))]
		}
		baseSlug := sanitizeAgentSlug(label)
		usedNames[baseSlug]++
		name := "/root/" + baseSlug
		if usedNames[baseSlug] > 1 {
			name = fmt.Sprintf("/root/%s-%d", baseSlug, usedNames[baseSlug])
		}

		sub := SessionSubagent{
			ID:    sf.ConversationID,
			Name:  name,
			Label: label,
			Role:  strings.TrimSpace(sf.Descriptor.TypeName),
			State: "idle",
		}
		switch strings.ToUpper(sf.State) {
		case "SUBAGENT_STATE_KILLED", "SUBAGENT_STATE_STOPPED", "SUBAGENT_STATE_COMPLETED":
			sub.State = "done"
		}

		// Inspect the subagent's own transcript.jsonl tail for live state,
		// activity, and context occupancy.
		if tPath, valid := resolveAgyTranscriptPath(cfg, sf.ConversationID); valid {
			if rows := readAgyTranscriptTailRows(tPath, agyActivityTailBytes); len(rows) > 0 {
				var latestUsed int64
				var latestModel string
				for i := len(rows) - 1; i >= 0; i-- {
					r := rows[i]
					if r.Type == "PLANNER_RESPONSE" && (r.InputTokens > 0 || r.CacheReadTokens > 0) {
						latestUsed = r.InputTokens + r.CacheReadTokens
						if r.OutputTokens > 0 {
							latestUsed += r.OutputTokens
						}
						latestModel = r.Model
						break
					}
				}
				if latestUsed > 0 {
					w := agyModelRawWindow(latestModel)
					if latestUsed > w {
						w = latestUsed
					}
					u := latestUsed
					sub.Context = &u
					sub.Window = &w
				}

				last := rows[len(rows)-1]
				if ts, err := time.Parse(time.RFC3339Nano, last.CreatedAt); err == nil {
					ms := ts.UnixMilli()
					sub.LastResponse = &ms
				}
				if sub.State != "done" {
					working, act := classifyAgyTailActivity(rows)
					if working {
						sub.State = "working"
						sub.Activity = act
					} else if last.Type == "PLANNER_RESPONSE" {
						sub.State = "idle"
					}
				}
			}
		}

		parsed = append(parsed, parsedSub{
			spawnStep: sf.SpawnStepIndex,
			sub:       sub,
		})
	}

	sort.Slice(parsed, func(i, j int) bool {
		if parsed[i].spawnStep != parsed[j].spawnStep {
			return parsed[i].spawnStep < parsed[j].spawnStep
		}
		return parsed[i].sub.ID < parsed[j].sub.ID
	})
	out := make([]SessionSubagent, len(parsed))
	for i, p := range parsed {
		out[i] = p.sub
	}
	return out
}

func sanitizeAgentSlug(s string) string {
	var b strings.Builder
	prevDash := false
	for _, r := range strings.ToLower(strings.TrimSpace(s)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			prevDash = false
		} else if !prevDash && b.Len() > 0 {
			b.WriteByte('-')
			prevDash = true
		}
	}
	res := strings.Trim(b.String(), "-")
	if res == "" {
		return "subagent"
	}
	return res
}

func inspectAgyMainTranscript(cfg AgentConfig, sessionID string, notBefore time.Time) (working bool, activity string, tasks []SessionProcess) {
	tPath, valid := resolveAgyTranscriptPath(cfg, sessionID)
	if !valid {
		return false, "", nil
	}
	rows := readAgyTranscriptTailRows(tPath, agyActivityTailBytes)
	if len(rows) == 0 {
		return false, "", nil
	}

	working, activity = classifyAgyTailActivityAfter(rows, notBefore)

	// Infer active background `run_command` tasks from recent transcript rows
	// that started a task-<N> after any server restart/cancellation notice and
	// have not yet recorded a finish/cancel system message.
	activeTasks := make(map[string]string)
	taskOrder := make([]string, 0, 4)
	lastRunCmd := ""
	for _, r := range rows {
		if strings.Contains(r.Content, "All your subagents and background tasks have been stopped") {
			clear(activeTasks)
			taskOrder = taskOrder[:0]
			continue
		}
		for _, tc := range r.ToolCalls {
			if tc.Name == "run_command" && len(tc.Args) > 0 {
				var args struct {
					CommandLine string `json:"CommandLine"`
					ToolSummary string `json:"toolSummary"`
				}
				if json.Unmarshal(tc.Args, &args) == nil {
					cmd := strings.Trim(args.CommandLine, `"`)
					if cmd == "" {
						cmd = strings.Trim(args.ToolSummary, `"`)
					}
					if cmd != "" {
						lastRunCmd = cmd
					}
				}
			}
		}
		if r.Content != "" {
			if m := reAgyTaskStarted.FindStringSubmatch(r.Content); len(m) == 2 {
				tid := m[1]
				if _, exists := activeTasks[tid]; !exists {
					taskOrder = append(taskOrder, tid)
				}
				cmd := lastRunCmd
				if cmd == "" {
					cmd = tid
				}
				activeTasks[tid] = cmd
			}
			for _, m := range reAgyTaskFinished.FindAllStringSubmatch(r.Content, -1) {
				if len(m) == 2 {
					delete(activeTasks, m[1])
				}
			}
		}
	}

	for _, tid := range taskOrder {
		cmd, ok := activeTasks[tid]
		if !ok {
			continue
		}
		tasks = append(tasks, SessionProcess{
			ProcessID: tid,
			Command:   cmd,
			Stoppable: false,
		})
	}
	if len(tasks) > 0 && !working {
		working = true
		if len(tasks) == 1 {
			activity = "Waiting for 1 background task"
		} else {
			activity = fmt.Sprintf("Waiting for %d background tasks", len(tasks))
		}
	}
	return working, activity, tasks
}

func classifyAgyTailActivity(rows []agyTranscriptTailLine) (bool, string) {
	return classifyAgyTailActivityAfter(rows, time.Time{})
}

func classifyAgyTailActivityAfter(rows []agyTranscriptTailLine, notBefore time.Time) (bool, string) {
	if len(rows) == 0 {
		return false, ""
	}
	last := rows[len(rows)-1]
	switch last.Status {
	case "CANCELED", "CANCELLED", "ERROR", "FAILED":
		return false, ""
	}
	age := time.Duration(0)
	hasTime := false
	var ts time.Time
	if parsed, err := time.Parse(time.RFC3339Nano, last.CreatedAt); err == nil {
		ts = parsed
		age = time.Since(parsed)
		hasTime = true
	}
	if !notBefore.IsZero() && hasTime && !ts.After(notBefore) {
		return false, ""
	}

	if last.Status == "RUNNING" || last.Status == "PENDING" {
		if len(last.ToolCalls) > 0 && last.ToolCalls[0].Name != "" {
			return true, formatAgyToolActivity(last.ToolCalls[0].Name)
		}
		if last.Type == "PLANNER_RESPONSE" {
			return true, "Thinking"
		}
		return true, "Working"
	}

	if last.Type == "PLANNER_RESPONSE" {
		if len(last.ToolCalls) > 0 {
			// Model issued tool calls and is waiting for tool results.
			if !hasTime || age < 10*time.Minute {
				return true, formatAgyToolActivity(last.ToolCalls[0].Name)
			}
		}
		return false, ""
	}

	if (last.Type == "GENERIC" || last.Type == "USER_INPUT" || last.Type == "SYSTEM_MESSAGE") &&
		(!hasTime || age < agyActiveGenericWindow) {
		if strings.Contains(last.Content, "All your subagents and background tasks have been stopped") {
			return false, ""
		}
		return true, "Thinking"
	}
	return false, ""
}

func formatAgyToolActivity(toolName string) string {
	switch toolName {
	case "run_command":
		return "Running command"
	case "read_file":
		return "Reading file"
	case "edit_file", "write_file":
		return "Editing file"
	case "invoke_subagent":
		return "Launching subagent"
	case "send_message":
		return "Messaging subagent"
	case "call_mcp_tool":
		return "Running Code Mode"
	default:
		if toolName == "" {
			return "Working"
		}
		return "Running " + toolName
	}
}

func readAgyTranscriptTailRows(path string, maxBytes int64) []agyTranscriptTailLine {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer func() { _ = f.Close() }()

	info, err := f.Stat()
	if err != nil || info.Size() <= 0 {
		return nil
	}
	start := int64(0)
	if info.Size() > maxBytes {
		start = info.Size() - maxBytes
	}
	buf := make([]byte, info.Size()-start)
	n, err := f.ReadAt(buf, start)
	if err != nil && err != io.EOF {
		return nil
	}
	buf = buf[:n]
	if start > 0 {
		if nl := bytes.IndexByte(buf, '\n'); nl >= 0 {
			buf = buf[nl+1:]
		}
	}

	var rows []agyTranscriptTailLine
	for line := range bytes.SplitSeq(buf, []byte{'\n'}) {
		line = bytes.TrimSpace(line)
		if len(line) == 0 {
			continue
		}
		var row agyTranscriptTailLine
		if json.Unmarshal(line, &row) == nil && row.Type != "" {
			rows = append(rows, row)
		}
	}
	return rows
}

func mekugiStateDir() string {
	if base := strings.TrimSpace(os.Getenv("XDG_STATE_HOME")); base != "" {
		return filepath.Join(base, "mekugi")
	}
	if home, err := os.UserHomeDir(); err == nil && home != "" {
		return filepath.Join(home, ".local", "state", "mekugi")
	}
	return ""
}

type localDevboxCell struct {
	proc      SessionProcess
	startedMs int64
}

func readLocalDevboxActiveCells() []localDevboxCell {
	stateDir := mekugiStateDir()
	if stateDir == "" {
		return nil
	}
	data, err := os.ReadFile(filepath.Join(stateDir, "devbox-active-cells.json"))
	if err != nil || len(data) == 0 {
		return nil
	}
	var parsed struct {
		UpdatedMs int64 `json:"updatedMs"`
		Cells     []struct {
			CellID    string `json:"cellId"`
			Command   string `json:"command"`
			Workdir   string `json:"workdir"`
			StartedMs int64  `json:"startedMs"`
			Stoppable bool   `json:"stoppable"`
		} `json:"cells"`
	}
	if err := json.Unmarshal(data, &parsed); err != nil {
		return nil
	}
	out := make([]localDevboxCell, 0, len(parsed.Cells))
	for _, c := range parsed.Cells {
		if c.CellID == "" {
			continue
		}
		cmd := strings.TrimSpace(c.Command)
		if cmd == "" {
			cmd = "devbox exec"
		}
		out = append(out, localDevboxCell{
			proc: SessionProcess{
				ProcessID:    c.CellID,
				MCPSessionID: "devbox",
				Command:      cmd,
				Workdir:      c.Workdir,
				Stoppable:    c.Stoppable,
			},
			startedMs: c.StartedMs,
		})
	}
	return out
}

func stopLocalDevboxCell(cellID string) (bool, error) {
	stateDir := mekugiStateDir()
	if stateDir == "" {
		return false, fmt.Errorf("mekugi state dir unavailable")
	}
	sockPath := filepath.Join(stateDir, "devbox-control.sock")
	conn, err := net.DialTimeout("unix", sockPath, 3*time.Second)
	if err != nil {
		return false, err
	}
	defer func() { _ = conn.Close() }()
	_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
	if _, err := fmt.Fprintf(conn, "%s\n", cellID); err != nil {
		return false, err
	}
	line, err := bufio.NewReader(conn).ReadString('\n')
	if err != nil && err != io.EOF {
		return false, err
	}
	resp := strings.TrimSpace(line)
	if resp == "OK" {
		return true, nil
	}
	if strings.HasPrefix(resp, "ERR") {
		return false, fmt.Errorf("%s", resp)
	}
	return true, nil
}
