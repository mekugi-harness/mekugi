package acpbridge

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"maps"
	"net/http"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

const (
	maxBufferedUpdates   = 2048
	wsSendQueueMaxMsgs   = 2048
	wsSendQueueMaxBytes  = 16 << 20 // 16 MiB cap; replays stay server-side via bridge/session/snapshot
	wsWriteTimeout       = 15 * time.Second
	wsMaxConcurrentCalls = 64
	listAgentsWaitGrace  = 1500 * time.Millisecond
)

var allowedProxyMethods = map[string]bool{
	"session/list":              true,
	"session/new":               true,
	"session/load":              true,
	"session/resume":            true,
	"session/prompt":            true,
	"session/cancel":            true,
	"session/set_title":         true,
	"session/set_mode":          true,
	"session/set_config_option": true,
	"session/fork":              true,
	"session/close":             true,
	"authenticate":              true,
}

type sessionKey struct {
	agentID   string
	sessionID string
}

type sessionState struct {
	answers               []*answerSource
	activeTurn            bool
	activePrompts         int
	turnGen               uint64
	followUpSource        string
	turnStartedAt         time.Time
	turnCancelled         bool
	recordedPromptPending bool
	startedByBridge       bool
	loaded                bool
	loading               bool
	loadWaitCh            chan struct{}
	loadErr               error
	staging               *sessionTranscript
	items                 []sessionItem
	toolIndex             map[string]int
	title                 string
	cwd                   string
	modes                 jsontext.Value
	models                jsontext.Value
	configOptions         jsontext.Value
	availableCommands     jsontext.Value
	usage                 *sessionUsage
	usageRawSize          int64
	usageModel            string
	usageSeq              uint64
	runtimeFlags          []string
	lastRuntimeJSON       []byte
	runtimeRefreshPending bool
	externalModTime       time.Time
	lastActivityAt        time.Time
	lastTurnEndedAt       time.Time
	lastAccessed          time.Time
	bufferedUpdates       []jsontext.Value
	subscribers           map[*wsClient]struct{}
	pendingPerms          map[string]*pendingPermission
	queued                []QueuedMessage
	nextQueueSeq          uint64
	handledSessionTools   map[string]struct{}
	handledSwitchTools    map[string]struct{}
	lastHookStep          int
	pendingUIErrors       []string
}

func (s *sessionState) isEmptyLocked() bool {
	return len(s.subscribers) == 0 && !s.activeTurn && !s.loading && !s.loaded && len(s.pendingPerms) == 0 && len(s.bufferedUpdates) == 0 && len(s.queued) == 0
}

func (s *sessionState) pendingPermissionPayloadsLocked() []PermissionRequestPayload {
	perms := make([]PermissionRequestPayload, 0, len(s.pendingPerms))
	for _, p := range s.pendingPerms {
		perms = append(perms, PermissionRequestPayload{
			AgentID:   p.agentID,
			SessionID: p.sessionID,
			RequestID: p.requestID,
			Params:    bytes.Clone(p.params),
		})
	}
	return perms
}

type pendingPermission struct {
	requestID  string
	agentID    string
	sessionID  string
	params     jsontext.Value
	agentReqID jsontext.Value
	proc       *runningProc
}

// PermissionRequestPayload is the payload for bridge/permission/request
// notifications and bridge/session/attach pendingPermissions entries.
type PermissionRequestPayload struct {
	AgentID   string         `json:"agentId"`
	SessionID string         `json:"sessionId"`
	RequestID string         `json:"requestId"`
	Params    jsontext.Value `json:"params"`
}

type permissionResolvedPayload struct {
	AgentID   string `json:"agentId"`
	SessionID string `json:"sessionId"`
	RequestID string `json:"requestId"`
}

type wsClient struct {
	conn     *websocket.Conn
	ctx      context.Context
	cancel   context.CancelFunc
	mu       sync.Mutex
	queue    [][]byte
	qBytes   int
	closed   bool
	notifyCh chan struct{}
}

func (c *wsClient) trySend(data []byte) {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return
	}
	if len(c.queue) >= wsSendQueueMaxMsgs || c.qBytes+len(data) > wsSendQueueMaxBytes {
		c.closed = true
		c.queue = nil
		c.qBytes = 0
		c.mu.Unlock()
		// Slow/stalled consumer exceeding bounded burst cap; drop its connection.
		c.cancel()
		return
	}
	c.queue = append(c.queue, data)
	c.qBytes += len(data)
	c.mu.Unlock()
	select {
	case c.notifyCh <- struct{}{}:
	default:
	}
}

func (c *wsClient) drainBatch() [][]byte {
	c.mu.Lock()
	if len(c.queue) == 0 {
		c.mu.Unlock()
		return nil
	}
	batch := c.queue
	c.queue = nil
	c.qBytes = 0
	c.mu.Unlock()
	return batch
}

func (c *wsClient) closeQueue() {
	c.mu.Lock()
	c.closed = true
	c.queue = nil
	c.qBytes = 0
	c.mu.Unlock()
}

// Bridge manages configured ACP agent processes and multi-client WebSocket sessions.
type Bridge struct {
	compiler  answerWorker
	answerBin string
	ctx       context.Context
	cancel    context.CancelFunc

	agentOrder []string
	agents     map[string]*agentProcess

	figureDir           string
	stateDir            string
	figureUpstreamURL   string
	figureUpstreamToken string
	environmentFactsBin string
	onClose             func() error
	httpClient          *http.Client

	persistMu        sync.Mutex
	mu               sync.Mutex
	closed           bool
	clients          map[*wsClient]struct{}
	sessions         map[sessionKey]*sessionState
	managedSessions  map[sessionKey]int64
	wakeups          map[sessionKey][]SessionWakeup
	sessionOverrides map[sessionKey]sessionOverride
	sessionMCPOwners map[sessionKey]string
	boundMCPSessions map[string]string
	wakeupNotify     chan struct{}
	pendingPerms     map[string]*pendingPermission
	permSeq          atomic.Int64

	turnWG sync.WaitGroup
}

// New constructs an ACP bridge and begins initializing configured agents.
func New(cfg Config) (*Bridge, error) {
	ctx, cancel := context.WithCancel(context.Background())
	figureDir := strings.TrimSpace(cfg.FigureDir)
	if figureDir == "" {
		figureDir = defaultFigureDir()
	}
	b := &Bridge{
		ctx:                 ctx,
		cancel:              cancel,
		agents:              make(map[string]*agentProcess, len(cfg.Agents)),
		figureDir:           figureDir,
		stateDir:            strings.TrimSpace(cfg.StateDir),
		figureUpstreamURL:   strings.TrimRight(strings.TrimSpace(cfg.FigureUpstreamURL), "/"),
		figureUpstreamToken: strings.TrimSpace(cfg.FigureUpstreamToken),
		environmentFactsBin: strings.TrimSpace(cfg.EnvironmentFactsBin),
		onClose:             cfg.OnClose,
		httpClient:          &http.Client{Timeout: figureUpstreamTimeout},
		clients:             make(map[*wsClient]struct{}),
		sessions:            make(map[sessionKey]*sessionState),
		managedSessions:     make(map[sessionKey]int64),
		wakeups:             make(map[sessionKey][]SessionWakeup),
		sessionOverrides:    make(map[sessionKey]sessionOverride),
		sessionMCPOwners:    make(map[sessionKey]string),
		boundMCPSessions:    make(map[string]string),
		wakeupNotify:        make(chan struct{}, 1),
		pendingPerms:        make(map[string]*pendingPermission),
	}
	b.answerBin = resolveEnvironmentFactsBin(cfg.EnvironmentFactsBin)
	b.loadManagedSessions()
	b.loadWakeupsAndOverrides()

	for _, raw := range cfg.Agents {
		ac := raw
		ac.ID = strings.TrimSpace(ac.ID)
		ac.Command = strings.TrimSpace(ac.Command)
		if ac.ID == "gemini" || ac.Kind == "gemini" {
			cancel()
			return nil, errors.New("Gemini Web is a native provider. Remove its ACP entry and start the connector with --gemini-web")
		}
		if ac.ID == "" {
			cancel()
			return nil, errors.New("acp agent id must not be empty")
		}
		if ac.Command == "" {
			cancel()
			return nil, fmt.Errorf("acp agent %q command must not be empty", ac.ID)
		}
		if _, dup := b.agents[ac.ID]; dup {
			cancel()
			return nil, fmt.Errorf("duplicate acp agent id %q", ac.ID)
		}
		if ac.ContextWindow <= 0 && ac.ContextWindowPercent <= 0 {
			ac.ContextWindow, ac.ContextWindowPercent = ResolveContextWindow()
		}
		if ac.Label == "" {
			ac.Label = ac.ID
		}
		if ac.Kind == "" {
			ac.Kind = "acp"
		}
		ap := newAgentProcess(b, ac)
		b.agentOrder = append(b.agentOrder, ac.ID)
		b.agents[ac.ID] = ap
	}

	// Eagerly start configured agents in the background so readiness and
	// capabilities are available promptly without blocking bridge construction.
	for _, id := range b.agentOrder {
		ap := b.agents[id]
		go func() {
			_, _ = ap.ensureProcess(b.ctx, true)
		}()
		ap.refreshQuotaAsync()
	}
	go b.runRuntimePoller()
	go b.runWakeupRunner()

	return b, nil
}

// Close shuts down all managed ACP agent processes and active WebSocket clients.
func (b *Bridge) Close() error {
	b.mu.Lock()
	if b.closed {
		b.mu.Unlock()
		return nil
	}
	b.closed = true
	for client := range b.clients {
		client.cancel()
	}
	b.mu.Unlock()

	b.cancel()
	for _, id := range b.agentOrder {
		b.agents[id].close()
	}
	b.turnWG.Wait()
	b.compiler.close()
	if b.onClose != nil {
		return b.onClose()
	}
	return nil
}

// ListAgents returns the current status of all configured ACP agents.
func (b *Bridge) ListAgents() []AgentInfo {
	waitCtx, cancel := context.WithTimeout(b.ctx, listAgentsWaitGrace)
	defer cancel()
	for _, id := range b.agentOrder {
		b.agents[id].waitIfStarting(waitCtx)
	}
	return b.snapshotAgents()
}

func (b *Bridge) snapshotAgents() []AgentInfo {
	infos := make([]AgentInfo, 0, len(b.agentOrder))
	for _, id := range b.agentOrder {
		infos = append(infos, b.agents[id].snapshot())
	}
	return infos
}

// ServeWS handles an already-authenticated WebSocket connection carrying mekugi.acp.v1 JSON-RPC.
func (b *Bridge) ServeWS(ctx context.Context, conn *websocket.Conn) {
	wsCtx, cancel := context.WithCancel(ctx)
	stopBridge := context.AfterFunc(b.ctx, cancel)
	defer stopBridge()
	defer cancel()

	client := &wsClient{
		conn:     conn,
		ctx:      wsCtx,
		cancel:   cancel,
		notifyCh: make(chan struct{}, 1),
	}

	b.mu.Lock()
	if b.closed {
		b.mu.Unlock()
		return
	}
	b.clients[client] = struct{}{}
	initialWakeups := b.nextWakeupsMapLocked()
	b.mu.Unlock()
	if len(initialWakeups) > 0 {
		b.sendNotificationToClients([]*wsClient{client}, "bridge/wakeups/changed", &struct {
			NextAt map[string]int64 `json:"nextAt"`
		}{
			NextAt: initialWakeups,
		})
	}

	defer func() {
		b.removeClient(client)
	}()

	writerDone := make(chan struct{})
	go func() {
		defer close(writerDone)
		defer client.closeQueue()
		for {
			batch := client.drainBatch()
			if len(batch) == 0 {
				select {
				case <-wsCtx.Done():
					return
				case <-client.notifyCh:
					continue
				}
			}
			for i, payload := range batch {
				batch[i] = nil
				if wsCtx.Err() != nil {
					return
				}
				err := controlapi.WriteMessage(wsCtx, conn, websocket.MessageText, bytes.NewReader(payload), wsWriteTimeout)
				if err != nil {
					cancel()
					return
				}
			}
		}
	}()

	sem := make(chan struct{}, wsMaxConcurrentCalls)
	var handlers sync.WaitGroup

readLoop:
	for {
		typ, data, err := conn.Read(wsCtx)
		if err != nil || typ != websocket.MessageText {
			break
		}
		var msg rpcMessage
		if uErr := json.Unmarshal(data, &msg); uErr != nil || msg.JSONRPC != "2.0" || msg.Method == "" {
			b.sendError(client, msg.ID, -32600, "invalid JSON-RPC request")
			continue
		}

		select {
		case sem <- struct{}{}:
		case <-wsCtx.Done():
			break readLoop
		}
		handlers.Add(1)
		go func(req rpcMessage) {
			defer func() {
				<-sem
				handlers.Done()
			}()
			b.handleClientMessage(client, req)
		}(msg)
	}

	cancel()
	handlers.Wait()
	<-writerDone
}

func (b *Bridge) removeClient(client *wsClient) {
	b.mu.Lock()
	defer b.mu.Unlock()
	delete(b.clients, client)
	for key, sess := range b.sessions {
		delete(sess.subscribers, client)
		if sess.isEmptyLocked() {
			delete(b.sessions, key)
		}
	}
}

func (b *Bridge) handleClientMessage(client *wsClient, msg rpcMessage) {
	switch msg.Method {
	case "bridge/agents/list":
		b.handleAgentsList(client, msg)
	case "bridge/agent/catalog":
		b.handleAgentCatalog(client, msg)
	case "bridge/agent/usage":
		b.handleAgentUsage(client, msg)
	case "bridge/files/search":
		b.handleFilesSearch(client, msg)
	case "bridge/session/attach":
		b.handleSessionAttach(client, msg)
	case "bridge/session/snapshot":
		b.handleSessionSnapshot(client, msg)
	case "bridge/session/detach":
		b.handleSessionDetach(client, msg)
	case "bridge/session/queue/add":
		b.handleSessionQueueAdd(client, msg)
	case "bridge/session/queue/take":
		b.handleSessionQueueTake(client, msg)
	case "bridge/session/queue/steer":
		b.handleSessionQueueSteer(client, msg)
	case "bridge/session/queue/delete":
		b.handleSessionQueueDelete(client, msg)
	case "bridge/permission/respond":
		b.handlePermissionRespond(client, msg)
	case "bridge/process/stop":
		b.handleProcessStop(client, msg)
	default:
		if !allowedProxyMethods[msg.Method] {
			b.sendError(client, msg.ID, -32601, fmt.Sprintf("method %q not found", msg.Method))
			return
		}
		b.handleProxiedMethod(client, msg)
	}
}

func (b *Bridge) handleAgentsList(client *wsClient, msg rpcMessage) {
	var wg sync.WaitGroup
	for _, id := range b.agentOrder {
		ap := b.agents[id]
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, _ = ap.ensureProcess(client.ctx, false)
		}()
	}
	wg.Wait()
	if len(msg.ID) == 0 {
		return
	}
	b.mu.Lock()
	wakeups := b.nextWakeupsMapLocked()
	b.mu.Unlock()
	type agentsListResult struct {
		Agents  []AgentInfo      `json:"agents"`
		Wakeups map[string]int64 `json:"wakeups,omitempty"`
	}
	b.sendResult(client, msg.ID, &agentsListResult{
		Agents:  b.snapshotAgents(),
		Wakeups: wakeups,
	})
}

func (b *Bridge) handleAgentCatalog(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID string `json:"agentId"`
		Cwd     string `json:"cwd,omitempty"`
		Refresh bool   `json:"refresh,omitempty"`
	}
	if len(msg.Params) > 0 {
		_ = json.Unmarshal(msg.Params, &params)
	}
	agent, ok := b.agents[params.AgentID]
	if !ok {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
		return
	}
	if !params.Refresh {
		if cached := agent.cachedCatalog(); len(cached) > 0 {
			b.sendRawResult(client, msg.ID, cached)
			return
		}
	}
	proc, err := agent.ensureProcess(client.ctx, false)
	if err != nil {
		b.sendError(client, msg.ID, -32000, fmt.Sprintf("agent %q unavailable: %v", agent.cfg.ID, err))
		return
	}
	cwd := params.Cwd
	if cwd == "" {
		cwd = agent.cfg.DefaultCwd
	}
	if cwd == "" {
		cwd = "/tmp"
	}
	newParams, err := json.Marshal(map[string]any{
		"cwd":        cwd,
		"mcpServers": []any{},
	})
	if err != nil {
		b.sendError(client, msg.ID, -32603, err.Error())
		return
	}
	reply, err := proc.call(client.ctx, "session/new", jsontext.Value(newParams))
	if err != nil {
		b.sendError(client, msg.ID, -32000, fmt.Sprintf("probe catalog: %v", err))
		return
	}
	if reply.Error != nil {
		b.sendError(client, msg.ID, reply.Error.Code, reply.Error.Message)
		return
	}
	if sid := extractSessionID(reply.Result, ""); sid != "" {
		if closeParams, mErr := json.Marshal(map[string]any{"sessionId": sid}); mErr == nil {
			_, _ = proc.call(proc.ctx, "session/close", jsontext.Value(closeParams))
		}
	}
	catalog := buildReconciledCatalog(agent.cfg, reply.Result)
	if len(catalog) > 0 {
		agent.setCatalog(catalog)
	} else {
		catalog = jsontext.Value(`{}`)
	}
	b.sendRawResult(client, msg.ID, catalog)
}

func (b *Bridge) handleAgentUsage(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID string `json:"agentId,omitempty"`
		Refresh bool   `json:"refresh,omitempty"`
	}
	if len(msg.Params) > 0 {
		_ = json.Unmarshal(msg.Params, &params)
	}
	var targets []*agentProcess
	if params.AgentID != "" {
		agent, ok := b.agents[params.AgentID]
		if !ok {
			b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
			return
		}
		targets = []*agentProcess{agent}
	} else {
		for _, id := range b.agentOrder {
			if ap := b.agents[id]; ap != nil {
				targets = append(targets, ap)
			}
		}
	}
	type agentUsageResult struct {
		Agents []AgentQuotaSnapshot `json:"agents"`
	}
	results := make([]*AgentQuotaSnapshot, len(targets))
	var wg sync.WaitGroup
	for i, agent := range targets {
		wg.Add(1)
		go func(idx int, ap *agentProcess) {
			defer wg.Done()
			snap, supported, err := ap.getQuota(client.ctx, params.Refresh)
			if err == nil && supported && snap != nil {
				results[idx] = snap
			}
		}(i, agent)
	}
	wg.Wait()
	if len(msg.ID) == 0 {
		return
	}
	out := make([]AgentQuotaSnapshot, 0, len(results))
	for _, snap := range results {
		if snap != nil {
			out = append(out, *snap)
		}
	}
	b.sendResult(client, msg.ID, &agentUsageResult{Agents: out})
}

func (b *Bridge) broadcast(method string, params any) {
	b.mu.Lock()
	clients := slices.Collect(maps.Keys(b.clients))
	b.mu.Unlock()
	b.sendNotificationToClients(clients, method, params)
}

func (b *Bridge) handleSessionAttach(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" {
		b.sendError(client, msg.ID, -32602, "agentId and sessionId are required")
		return
	}
	if _, ok := b.agents[params.AgentID]; !ok {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", params.AgentID))
		return
	}

	type attachResult struct {
		Attached           bool                       `json:"attached"`
		ActiveTurn         bool                       `json:"activeTurn"`
		TurnStartedAt      int64                      `json:"turnStartedAt,omitempty"`
		LastActivityAt     int64                      `json:"lastActivityAt,omitempty"`
		BufferedUpdates    []jsontext.Value           `json:"bufferedUpdates"`
		PendingPermissions []PermissionRequestPayload `json:"pendingPermissions"`
		Queued             []QueuedMessage            `json:"queued,omitempty"`
	}

	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}

	// Hold b.mu while subscribing AND enqueueing the attach reply so bufferedUpdates
	// and subsequent live broadcasts are strictly ordered without gaps or duplicates.
	b.mu.Lock()
	sess := b.getOrCreateSessionLocked(key)
	sess.subscribers[client] = struct{}{}

	updates := make([]jsontext.Value, len(sess.bufferedUpdates))
	for i, u := range sess.bufferedUpdates {
		updates[i] = bytes.Clone(u)
	}
	perms := sess.pendingPermissionPayloadsLocked()
	queued := sess.cloneQueuedLocked()
	var turnStartedAt, lastActivityAt int64
	if !sess.turnStartedAt.IsZero() {
		turnStartedAt = sess.turnStartedAt.UnixMilli()
	}
	if !sess.lastActivityAt.IsZero() {
		lastActivityAt = sess.lastActivityAt.UnixMilli()
	}
	res := attachResult{
		Attached:           true,
		ActiveTurn:         sess.activeTurn,
		TurnStartedAt:      turnStartedAt,
		LastActivityAt:     lastActivityAt,
		BufferedUpdates:    updates,
		PendingPermissions: perms,
		Queued:             queued,
	}
	b.sendResult(client, msg.ID, &res)
	b.mu.Unlock()
}

func (b *Bridge) handleSessionDetach(client *wsClient, msg rpcMessage) {
	var params struct {
		AgentID   string `json:"agentId"`
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.AgentID == "" || params.SessionID == "" {
		b.sendError(client, msg.ID, -32602, "agentId and sessionId are required")
		return
	}
	key := sessionKey{agentID: params.AgentID, sessionID: params.SessionID}
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		delete(sess.subscribers, client)
		if sess.isEmptyLocked() {
			delete(b.sessions, key)
		}
	}
	b.mu.Unlock()
	if len(msg.ID) > 0 {
		type detachResult struct {
			Detached bool `json:"detached"`
		}
		b.sendResult(client, msg.ID, &detachResult{Detached: true})
	}
}

func (b *Bridge) handlePermissionRespond(client *wsClient, msg rpcMessage) {
	var params struct {
		RequestID string         `json:"requestId"`
		Outcome   jsontext.Value `json:"outcome"`
	}
	if err := json.Unmarshal(msg.Params, &params); err != nil || params.RequestID == "" || len(params.Outcome) == 0 || !params.Outcome.IsValid() {
		b.sendError(client, msg.ID, -32602, "requestId and valid outcome are required")
		return
	}

	b.mu.Lock()
	perm, ok := b.pendingPerms[params.RequestID]
	if ok {
		delete(b.pendingPerms, params.RequestID)
		if sess, exists := b.sessions[sessionKey{agentID: perm.agentID, sessionID: perm.sessionID}]; exists {
			delete(sess.pendingPerms, params.RequestID)
		}
	}
	b.mu.Unlock()

	if !ok {
		b.sendError(client, msg.ID, -32602, "permission request not found or already resolved")
		return
	}

	resultPayload, err := json.Marshal(&struct {
		Outcome jsontext.Value `json:"outcome"`
	}{Outcome: params.Outcome})
	if err != nil {
		b.sendError(client, msg.ID, -32603, "failed to encode permission outcome")
		return
	}
	if err := perm.proc.respond(perm.agentReqID, resultPayload, nil); err != nil {
		b.sendError(client, msg.ID, -32000, fmt.Sprintf("failed to deliver permission response: %v", err))
		return
	}

	b.broadcastPermissionResolved(perm.agentID, perm.sessionID, perm.requestID)

	if len(msg.ID) > 0 {
		type okResult struct {
			OK bool `json:"ok"`
		}
		b.sendResult(client, msg.ID, &okResult{OK: true})
	}
}

func (b *Bridge) handleProxiedMethod(client *wsClient, msg rpcMessage) {
	var paramMap map[string]jsontext.Value
	if len(msg.Params) == 0 || msg.Params.Kind() != '{' || json.Unmarshal(msg.Params, &paramMap) != nil {
		b.sendError(client, msg.ID, -32602, "params must be a JSON object containing agentId")
		return
	}
	rawAgentID, ok := paramMap["agentId"]
	var agentID string
	if !ok || json.Unmarshal(rawAgentID, &agentID) != nil || agentID == "" {
		b.sendError(client, msg.ID, -32602, "agentId is required")
		return
	}
	agent, exists := b.agents[agentID]
	if !exists {
		b.sendError(client, msg.ID, -32602, fmt.Sprintf("unknown agentId %q", agentID))
		return
	}
	delete(paramMap, "agentId")

	var sessionID string
	if rawSessionID, hasSess := paramMap["sessionId"]; hasSess {
		_ = json.Unmarshal(rawSessionID, &sessionID)
	}

	var followUpSource string
	if raw, ok := paramMap["followUpSource"]; ok {
		if msg.Method != "session/prompt" || sessionID == "" || json.Unmarshal(raw, &followUpSource) != nil || followUpSource == "" {
			b.sendError(client, msg.ID, -32602, "followUpSource requires a session and a nonempty reply ID")
			return
		}
		delete(paramMap, "followUpSource")
	}

	startedHere := msg.Method == "session/new" || msg.Method == "session/fork"
	if !startedHere && sessionID != "" && (msg.Method == "session/load" || msg.Method == "session/resume") {
		b.mu.Lock()
		savedCwd := b.sessionOverrides[sessionKey{agentID: agentID, sessionID: sessionID}].Cwd
		b.mu.Unlock()
		if savedCwd != "" {
			if encoded, mErr := json.Marshal(savedCwd); mErr == nil {
				paramMap["cwd"] = encoded
			}
		}
	}
	var pendingOwnerID string
	if startedHere || msg.Method == "session/load" || msg.Method == "session/resume" {
		if startedHere {
			pendingOwnerID = newPendingMCPSessionOwner()
		}
		if err := mergeSessionParams(client.ctx, paramMap, agent.cfg, startedHere, pendingOwnerID, b.environmentFactsBin); err != nil {
			b.sendError(client, msg.ID, -32602, err.Error())
			return
		}
	}

	forwardParams, err := json.Marshal(paramMap, json.Deterministic(true))
	if err != nil {
		b.sendError(client, msg.ID, -32603, "failed to encode forwarded params")
		return
	}

	proc, err := agent.ensureProcess(client.ctx, true)
	if err != nil {
		b.sendError(client, msg.ID, -32000, err.Error())
		return
	}

	// ACP session/cancel is a notification on the agent pipe.
	if msg.Method == "session/cancel" {
		if err := proc.notify("session/cancel", forwardParams); err != nil {
			b.sendError(client, msg.ID, -32000, err.Error())
			return
		}
		if sessionID != "" {
			var cwd string
			key := sessionKey{agentID: agentID, sessionID: sessionID}
			b.mu.Lock()
			if sess, ok := b.sessions[key]; ok {
				cwd = sess.cwd
				b.cancelTurnLocked(key, sess, jsontext.Value(`{"stopReason":"cancelled"}`), "")
			}
			b.mu.Unlock()
			if cwd == "" {
				cwd = agent.cfg.DefaultCwd
			}
			b.scheduleRuntimeRefresh(agent.cfg, sessionID, cwd)
		}
		b.sendRawResult(client, msg.ID, jsontext.Value(`{}`))
		return
	}

	if msg.Method == "session/prompt" {
		b.handleSessionPrompt(client, agent, proc, sessionID, msg.ID, forwardParams, followUpSource)
		return
	}

	// Client notification (no ID).
	if len(msg.ID) == 0 {
		_ = proc.notify(msg.Method, forwardParams)
		return
	}

	// Subscribe before calling session/load or session/resume so streamed
	// replay session/update notifications are never dropped by a concurrent detach.
	var usageSeqBefore uint64
	if (msg.Method == "session/load" || msg.Method == "session/resume") && sessionID != "" {
		usageSeqBefore = b.subscribeClientAndUsageSeq(client, agentID, sessionID)
	}

	reply, err := proc.call(client.ctx, msg.Method, forwardParams)
	if msg.Method == "session/load" || msg.Method == "session/resume" {
		b.mu.Lock()
		if s := b.sessions[sessionKey{agentID: agentID, sessionID: sessionID}]; s != nil && !s.activeTurn && !s.loading {
			b.finishAnswersLocked(s, err != nil)
		}
		b.mu.Unlock()
	}
	if err != nil {
		if client.ctx.Err() == nil {
			b.sendError(client, msg.ID, -32000, err.Error())
		}
		return
	}
	if reply.Error != nil {
		if reply.Error.Code == -32001 {
			reason := strings.TrimSpace(reply.Error.Message)
			if reason == "" {
				reason = "Authentication expired. Re-authenticate to continue."
			}
			agent.applyAuthentication(proc, reason)
		}
		b.sendRPCError(client, msg.ID, reply.Error)
		return
	}

	switch msg.Method {
	case "authenticate":
		var authRes struct {
			Authenticated *bool  `json:"authenticated"`
			Error         string `json:"error"`
		}
		var reason string
		if json.Unmarshal(reply.Result, &authRes) == nil && authRes.Authenticated != nil && !*authRes.Authenticated {
			reason = strings.TrimSpace(authRes.Error)
			if reason == "" {
				reason = "Authentication expired. Re-authenticate to continue."
			}
		}
		agent.applyAuthentication(proc, reason)
	case "session/new", "session/load", "session/resume", "session/fork":
		sid := extractSessionID(reply.Result, sessionID)
		if msg.Method == "session/fork" && (sid == "" || sid == sessionID) {
			b.sendError(client, msg.ID, -32000, "Agent did not return a new session ID for the fork.")
			return
		}
		if sid != "" {
			b.subscribeClient(client, agentID, sid)
			adapter := adapterForKind(agent.cfg.Kind)
			key := sessionKey{agentID: agentID, sessionID: sid}
			var fields struct {
				Modes         jsontext.Value `json:"modes"`
				Models        jsontext.Value `json:"models"`
				ConfigOptions jsontext.Value `json:"configOptions"`
			}
			_ = json.Unmarshal(reply.Result, &fields)
			var modelID string
			if len(fields.Models) > 0 {
				var m struct {
					CurrentModelID string `json:"currentModelId"`
				}
				if json.Unmarshal(fields.Models, &m) == nil {
					modelID = m.CurrentModelID
				}
			}
			var (
				managed     bool
				managedSnap []managedSessionRecord
			)
			b.mu.Lock()
			sess := b.getOrCreateSessionLocked(key)
			if startedHere {
				_, managedSnap = b.markSessionManagedLocked(key)
				sess.startedByBridge = true
				if pendingOwnerID != "" {
					b.sessionMCPOwners[key] = pendingOwnerID
				}
				// A fork has inherited history to replay on its first snapshot.
				sess.loaded = msg.Method == "session/new"
				sess.lastAccessed = time.Now()
				if modelID != "" {
					sess.usageModel = modelID
				}
			}
			managed = startedHere || sess.startedByBridge
			b.mu.Unlock()
			b.persistManagedSessions(managedSnap)
			effectiveWin := adapter.ResolveSessionContextWindow(agent.cfg, modelID, 0, 0, managed)
			if startedHere {
				recModes, recOpts, flags := adapter.ReconcileSessionState(agent.cfg, fields.Modes, fields.ConfigOptions, true, effectiveWin)
				b.mu.Lock()
				if curSess, ok := b.sessions[key]; ok {
					curSess.modes = bytes.Clone(recModes)
					curSess.models = bytes.Clone(fields.Models)
					curSess.configOptions = bytes.Clone(recOpts)
					curSess.runtimeFlags = flags
				}
				b.mu.Unlock()
			}
			if (msg.Method == "session/load" || msg.Method == "session/resume") && agent.cfg.Kind == "agy" {
				b.maybeEmitAgyTranscriptUsage(client, agent.cfg, sid, usageSeqBefore)
			}
			reply.Result = reconcileSessionResultPayload(agent.cfg, reply.Result, managed, effectiveWin)
		}
		if catalog := buildReconciledCatalog(agent.cfg, reply.Result); len(catalog) > 0 {
			agent.setCatalog(catalog)
		}
	case "session/set_mode":
		if sessionID != "" {
			var mp struct {
				ModeID string `json:"modeId"`
			}
			if json.Unmarshal(forwardParams, &mp) == nil && mp.ModeID != "" {
				b.mu.Lock()
				if sess, ok := b.sessions[sessionKey{agentID: agentID, sessionID: sessionID}]; ok {
					sess.modes = setCurrentModeID(sess.modes, mp.ModeID)
					sess.configOptions = setModeConfigCurrentValue(sess.configOptions, mp.ModeID)
				}
				b.mu.Unlock()
			}
		}
	case "session/set_config_option":
		if sessionID != "" {
			var res struct {
				ConfigOptions jsontext.Value `json:"configOptions"`
			}
			if json.Unmarshal(reply.Result, &res) == nil && len(res.ConfigOptions) > 0 {
				adapter := adapterForKind(agent.cfg.Kind)
				b.mu.Lock()
				if sess, ok := b.sessions[sessionKey{agentID: agentID, sessionID: sessionID}]; ok {
					_, recOpts, flags := adapter.ReconcileSessionState(agent.cfg, sess.modes, res.ConfigOptions, sess.startedByBridge, sess.effectiveWindowLocked())
					sess.configOptions = bytes.Clone(recOpts)
					if len(flags) > 0 {
						sess.runtimeFlags = flags
					}
					if updated, ok := injectFieldIntoJSONObject(reply.Result, "configOptions", recOpts); ok {
						reply.Result = updated
					}
				}
				b.mu.Unlock()
			}
		}
	case "session/list":
		reply.Result = b.overlaySessionList(agentID, reply.Result)
	case "session/close":
		if sessionID != "" {
			b.cleanupSession(agentID, sessionID)
		}
	}

	result := reply.Result
	if len(result) == 0 {
		result = jsontext.Value(`{}`)
	}
	b.sendRawResult(client, msg.ID, result)
}

// handleSessionPrompt executes a turn owned by the agent process rather than the
// calling WebSocket connection, so browser disconnects do not cancel the turn.
func (b *Bridge) handleSessionPrompt(client *wsClient, agent *agentProcess, proc *runningProc, sessionID string, reqID jsontext.Value, forwardParams jsontext.Value, followUpSource string) {
	key := sessionKey{agentID: agent.cfg.ID, sessionID: sessionID}
	var turnGen uint64
	if sessionID != "" {
		b.mu.Lock()
		if followUpSource != "" {
			s := b.sessions[key]
			if s == nil || s.followUpSource != followUpSource || s.loading || s.activeTurn ||
				s.activePrompts != 0 || len(s.pendingPerms) != 0 || len(s.queued) != 0 {
				b.mu.Unlock()
				b.sendError(client, reqID, -32000, "This follow-up is no longer available.")
				return
			}
		} else if err := b.waitForSessionLoadLocked(client.ctx, key); err != nil {
			b.mu.Unlock()
			if len(reqID) > 0 && client.ctx.Err() == nil {
				b.sendError(client, reqID, -32000, err.Error())
			}
			return
		}
		sess := b.getOrCreateSessionLocked(key)
		sess.subscribers[client] = struct{}{}
		_, managedSnap, usageUpdate, usageSubs := b.promoteSessionManagedLocked(key, sess, agent.cfg)
		now := time.Now()
		sess.activePrompts++
		sess.activeTurn = true
		sess.turnCancelled = false
		sess.lastActivityAt = now
		sess.lastTurnEndedAt = time.Time{}
		if sess.activePrompts == 1 {
			sess.turnStartedAt = now
			sess.bufferedUpdates = nil
		}
		turnGen = sess.turnGen
		sess.recordUserPromptLocked(forwardParams)
		if len(sess.pendingUIErrors) > 0 {
			notice := fmt.Sprintf(
				"[mekugi-ui render error in your previous message: %s. The UI showed an error card instead of rendering the block; fix the mekugi-ui syntax/schema if you resend or update it.]",
				strings.Join(sess.pendingUIErrors, "; "),
			)
			sess.pendingUIErrors = nil
			if updated, ok := prependPromptNotice(forwardParams, notice); ok {
				forwardParams = updated
			}
		}
		b.mu.Unlock()
		b.persistManagedSessions(managedSnap)
		if usageUpdate != nil {
			b.broadcastUsageUpdate(usageSubs, key, *usageUpdate)
		}
	}

	type promptOutcome struct {
		reply rpcMessage
		err   error
	}
	done := make(chan promptOutcome, 1)

	b.turnWG.Add(1)
	go func() {
		defer b.turnWG.Done()
		reply, err := proc.call(proc.ctx, "session/prompt", forwardParams)
		if sessionID != "" {
			b.finishPromptAndMaybeDrain(agent, proc, key, turnGen, reply, err)
		} else {
			agent.refreshQuotaAsync()
		}
		done <- promptOutcome{reply: reply, err: err}
	}()

	select {
	case out := <-done:
		if len(reqID) == 0 {
			return
		}
		if out.err != nil {
			b.sendError(client, reqID, -32000, out.err.Error())
			return
		}
		if out.reply.Error != nil {
			b.sendRPCError(client, reqID, out.reply.Error)
			return
		}
		result := out.reply.Result
		if len(result) == 0 {
			result = jsontext.Value(`{}`)
		}
		b.sendRawResult(client, reqID, result)
	case <-client.ctx.Done():
		// Browser disconnected; leave turn running on the server-owned agent process.
	}
}

func (b *Bridge) handleAgentNotification(agentID, method string, rawParams jsontext.Value) {
	var paramMap map[string]jsontext.Value
	if len(rawParams) > 0 && rawParams.Kind() == '{' {
		_ = json.Unmarshal(rawParams, &paramMap)
	}
	if paramMap == nil {
		paramMap = make(map[string]jsontext.Value)
	}
	var sessionID string
	if rawSessionID, ok := paramMap["sessionId"]; ok {
		_ = json.Unmarshal(rawSessionID, &sessionID)
	}
	encodedAgentID, _ := json.Marshal(agentID)
	paramMap["agentId"] = encodedAgentID
	if method == "session/update" && sessionID != "" {
		key := sessionKey{agentID: agentID, sessionID: sessionID}
		b.mu.Lock()
		sess := b.getOrCreateSessionLocked(key)
		var agentCfg AgentConfig
		if ap, ok := b.agents[agentID]; ok {
			agentCfg = ap.cfg
		}
		shouldCheckAgyHooks := false
		incomingStep := 0
		lastHookStep := sess.lastHookStep
		if agentCfg.Kind == "agy" && !sess.loading && len(sess.items) > 0 && sess.items[len(sess.items)-1].Kind == "assistant" {
			var updateHead struct {
				SessionUpdate string `json:"sessionUpdate"`
				MessageID     string `json:"messageId"`
			}
			if json.Unmarshal(paramMap["update"], &updateHead) == nil {
				last := sess.items[len(sess.items)-1]
				incomingStep = parseAgyStepID(updateHead.MessageID)
				switch updateHead.SessionUpdate {
				case "tool_call":
					shouldCheckAgyHooks = true
				case "agent_thought_chunk":
					shouldCheckAgyHooks = incomingStep == 0 || last.stepIndex == 0 || incomingStep > last.stepIndex
				case "agent_message_chunk":
					shouldCheckAgyHooks = incomingStep > 0 && last.stepIndex > 0 && incomingStep > last.stepIndex
				}
			}
		}
		if shouldCheckAgyHooks {
			b.mu.Unlock()
			b.syncLiveAgyHooks(agentCfg, key, lastHookStep, incomingStep)
			b.mu.Lock()
			sess = b.getOrCreateSessionLocked(key)
		}
		enrichedUpdate, sideEffect := sess.applyUpdateLocked(paramMap["update"], agentCfg, b.codeModeMCPBaseURL() != "")
		if sideEffect != nil && sideEffect.discardAnswer {
			b.mu.Unlock()
			return
		}
		if sideEffect != nil && sideEffect.answer != nil {
			b.queueAnswerLocked(key, sess, sideEffect)
			b.mu.Unlock()
			return
		}
		isLoading := sess.loading
		var overrides []sessionOverrideRecord
		if sideEffect != nil && sideEffect.title != "" {
			saved := b.sessionOverrides[key]
			sideEffect.titleItem.recordTitleChange(saved.Title, sideEffect.title)
			enrichedUpdate, _ = injectFieldIntoJSONObject(paramMap["update"], "mekugiItems", sideEffect.titleItem.MekugiItems)
			saved.Title = sideEffect.title
			b.sessionOverrides[key] = saved
			overrides = b.snapshotSessionOverridesLocked()
			sess.title = saved.Title
		} else if sideEffect != nil && sideEffect.providerTitle {
			// AGY's own session name must not replace a tool rename.
			if title := b.sessionOverrides[key].Title; title != "" {
				sess.title = title
				encoded, _ := json.Marshal(title)
				enrichedUpdate, _ = injectFieldIntoJSONObject(paramMap["update"], "title", encoded)
			}
		}
		b.mu.Unlock()
		if overrides != nil {
			b.persistSessionOverrides(overrides)
			b.broadcast("bridge/session/title/changed", &struct {
				AgentID   string `json:"agentId"`
				SessionID string `json:"sessionId"`
				Title     string `json:"title"`
			}{agentID, sessionID, sideEffect.title})
		}

		// Run external enrichment (Code Mode receipts via HTTP or agy settings.json)
		// outside b.mu so slow I/O never stalls other sessions or clients.
		if sideEffect != nil {
			if sideEffect.scheduleWakeup != nil {
				b.recordSessionWakeup(key, *sideEffect.scheduleWakeup)
			}
			if sideEffect.switchProjectCwd != "" {
				b.recordSessionCwd(key, sideEffect.switchProjectCwd)
			}
			var receipt codeModeReceipt
			var reconciledOpts jsontext.Value
			var reconciledFlags []string
			if sideEffect.receiptCode != "" && sideEffect.receiptOutput != "" {
				if rec, found := b.fetchCodeModeReceipt(b.ctx, sideEffect.receiptCode, sideEffect.receiptOutput); found {
					receipt = rec
					if rec.MCPSessionID != "" && key.sessionID != "" {
						b.bindMCPSessionOwner(b.ctx, key.sessionID, rec.MCPSessionID)
					}
				}
			}
			if len(sideEffect.reconcileConfigOpts) > 0 {
				adapter := adapterForKind(agentCfg.Kind)
				_, opts, flags := adapter.ReconcileSessionState(
					agentCfg,
					sideEffect.reconcileModes,
					sideEffect.reconcileConfigOpts,
					sideEffect.startedByBridge,
					sideEffect.effectiveWindow,
				)
				reconciledOpts = opts
				reconciledFlags = flags
			}
			if !receipt.empty() || len(reconciledOpts) > 0 || len(reconciledFlags) > 0 {
				var receiptCwd string
				b.mu.Lock()
				if curSess, ok := b.sessions[key]; ok {
					if !receipt.empty() {
						if item := curSess.attachReceiptLocked(sideEffect.receiptToolCallID, receipt); item != nil && !isLoading {
							receiptCwd = curSess.takeCwdChangeLocked(item)
						}
						if len(receipt.Items) > 0 {
							if enriched, ok := injectFieldIntoJSONObject(paramMap["update"], "mekugiItems", receipt.Items); ok {
								enrichedUpdate = enriched
							}
						} else if len(receipt.Ops) > 0 {
							if enriched, ok := injectFieldIntoJSONObject(paramMap["update"], "mekugiOps", receipt.Ops); ok {
								enrichedUpdate = enriched
							}
						}
					}
					if len(reconciledOpts) > 0 {
						curSess.configOptions = bytes.Clone(reconciledOpts)
						if enriched, ok := injectFieldIntoJSONObject(paramMap["update"], "configOptions", reconciledOpts); ok {
							enrichedUpdate = enriched
						}
					}
					if len(reconciledFlags) > 0 {
						curSess.runtimeFlags = reconciledFlags
					}
				}
				b.mu.Unlock()
				if receiptCwd != "" {
					b.recordSessionCwd(key, receiptCwd)
				}
			}
		}

		// During server-side singleflight session/load, updates are folded into
		// sess.staging in memory and served via bridge/session/snapshot rather
		// than blasted raw over client WebSockets.
		if isLoading {
			return
		}

		if len(enrichedUpdate) > 0 {
			paramMap["update"] = enrichedUpdate
		}
		enrichedParams, wireMsg := encodeNotification(method, paramMap)
		if wireMsg == nil {
			return
		}
		var refreshCwd string
		wantRefresh := sideEffect != nil && sideEffect.refreshRuntime
		b.mu.Lock()
		if curSess, ok := b.sessions[key]; ok {
			if curSess.loading {
				b.mu.Unlock()
				return
			}
			curSess.publishUpdateLocked(enrichedParams, wireMsg)
			if wantRefresh && len(curSess.subscribers) > 0 {
				refreshCwd = curSess.cwd
				if refreshCwd == "" {
					refreshCwd = agentCfg.DefaultCwd
				}
			} else {
				wantRefresh = false
			}
		} else {
			wantRefresh = false
		}
		b.mu.Unlock()
		if wantRefresh {
			b.scheduleRuntimeRefresh(agentCfg, sessionID, refreshCwd)
		}
		return
	}

	_, wireMsg := encodeNotification(method, paramMap)
	if wireMsg == nil {
		return
	}
	b.mu.Lock()
	defer b.mu.Unlock()

	if sessionID != "" {
		if sess, ok := b.sessions[sessionKey{agentID: agentID, sessionID: sessionID}]; ok && len(sess.subscribers) > 0 {
			for client := range sess.subscribers {
				client.trySend(wireMsg)
			}
			return
		}
	}
	for client := range b.clients {
		client.trySend(wireMsg)
	}
}

func (b *Bridge) handleAgentRequest(agentID string, proc *runningProc, msg rpcMessage) {
	if msg.Method != "session/request_permission" {
		_ = proc.respond(msg.ID, nil, &rpcError{
			Code:    -32601,
			Message: fmt.Sprintf("client method %q not supported by bridge", msg.Method),
		})
		return
	}

	var sessionID string
	if len(msg.Params) > 0 && msg.Params.Kind() == '{' {
		var p struct {
			SessionID string `json:"sessionId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			sessionID = p.SessionID
		}
	}

	reqID := fmt.Sprintf("perm-%d", b.permSeq.Add(1))
	perm := &pendingPermission{
		requestID:  reqID,
		agentID:    agentID,
		sessionID:  sessionID,
		params:     bytes.Clone(msg.Params),
		agentReqID: bytes.Clone(msg.ID),
		proc:       proc,
	}

	payload := PermissionRequestPayload{
		AgentID:   agentID,
		SessionID: sessionID,
		RequestID: reqID,
		Params:    perm.params,
	}
	paramsBytes, err := json.Marshal(&payload)
	if err != nil {
		return
	}
	wireMsg, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		Method:  "bridge/permission/request",
		Params:  paramsBytes,
	})
	if err != nil {
		return
	}

	b.mu.Lock()
	b.pendingPerms[reqID] = perm
	var targets map[*wsClient]struct{}
	if sessionID != "" {
		sess := b.getOrCreateSessionLocked(sessionKey{agentID: agentID, sessionID: sessionID})
		sess.pendingPerms[reqID] = perm
		if len(sess.subscribers) > 0 {
			targets = sess.subscribers
		}
	}
	if len(targets) == 0 {
		targets = b.clients
	}
	for client := range targets {
		client.trySend(wireMsg)
	}
	b.mu.Unlock()
}

func (b *Bridge) broadcastPermissionResolved(agentID, sessionID, requestID string) {
	paramsBytes, err := json.Marshal(&permissionResolvedPayload{
		AgentID:   agentID,
		SessionID: sessionID,
		RequestID: requestID,
	})
	if err != nil {
		return
	}
	wireMsg, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		Method:  "bridge/permission/resolved",
		Params:  paramsBytes,
	})
	if err != nil {
		return
	}

	b.mu.Lock()
	var targets map[*wsClient]struct{}
	if sessionID != "" {
		if sess, ok := b.sessions[sessionKey{agentID: agentID, sessionID: sessionID}]; ok && len(sess.subscribers) > 0 {
			targets = sess.subscribers
		}
	}
	if len(targets) == 0 {
		targets = b.clients
	}
	for client := range targets {
		client.trySend(wireMsg)
	}
	b.mu.Unlock()
}

func (b *Bridge) cancelTurnLocked(key sessionKey, sess *sessionState, result jsontext.Value, reason string) {
	// Invalidate returning prompts before answer settlement releases b.mu.
	wasActive := sess.activeTurn || sess.activePrompts > 0
	sess.turnGen++
	sess.turnCancelled = true
	sess.activePrompts = 0
	sess.activeTurn = false
	sess.turnStartedAt = time.Time{}
	sess.recordedPromptPending = false
	sess.lastTurnEndedAt = time.Now()
	b.finishAnswersLocked(sess, true)
	if wasActive {
		b.broadcastTurnEnded(sess.subscriberSliceLocked(), key, result, reason, "")
	}
}

func (b *Bridge) onProcessExit(agentID string, proc *runningProc) {
	type resolvedItem struct {
		agentID, sessionID, requestID string
	}
	var toResolve []resolvedItem
	b.mu.Lock()
	for id, perm := range b.pendingPerms {
		if perm.proc == proc {
			delete(b.pendingPerms, id)
			if sess, ok := b.sessions[sessionKey{agentID: perm.agentID, sessionID: perm.sessionID}]; ok {
				delete(sess.pendingPerms, id)
			}
			toResolve = append(toResolve, resolvedItem{perm.agentID, perm.sessionID, id})
		}
	}
	for key, sess := range maps.Clone(b.sessions) {
		if key.agentID == agentID {
			b.cancelTurnLocked(key, sess, nil, "agent process exited")
		}
	}
	b.mu.Unlock()

	for _, item := range toResolve {
		b.broadcastPermissionResolved(item.agentID, item.sessionID, item.requestID)
	}
}

func (b *Bridge) cleanupSession(agentID, sessionID string) {
	var toResolve []string
	key := sessionKey{agentID: agentID, sessionID: sessionID}
	b.mu.Lock()
	if sess, ok := b.sessions[key]; ok {
		for id := range sess.pendingPerms {
			delete(b.pendingPerms, id)
			toResolve = append(toResolve, id)
		}
		delete(b.sessions, key)
		b.finishAnswersLocked(sess, true)
	}
	delete(b.sessionMCPOwners, key)
	_, managedSnap := b.unmarkSessionManagedLocked(key)
	wakeupChanged, wakeupSnap, nextWakeups := b.clearSessionWakeupsLocked(key)
	cwdChanged, cwdSnap := b.clearSessionCwdLocked(key)
	b.mu.Unlock()
	b.persistManagedSessions(managedSnap)
	if wakeupChanged {
		b.persistWakeups(wakeupSnap)
		b.signalWakeupRunner()
		b.broadcastWakeupsChanged(nextWakeups)
	}
	if cwdChanged {
		b.persistSessionOverrides(cwdSnap)
	}

	for _, id := range toResolve {
		b.broadcastPermissionResolved(agentID, sessionID, id)
	}
}

func (b *Bridge) subscribeClient(client *wsClient, agentID, sessionID string) {
	b.mu.Lock()
	sess := b.getOrCreateSessionLocked(sessionKey{agentID: agentID, sessionID: sessionID})
	sess.subscribers[client] = struct{}{}
	b.mu.Unlock()
}

func (b *Bridge) subscribeClientAndUsageSeq(client *wsClient, agentID, sessionID string) uint64 {
	b.mu.Lock()
	sess := b.getOrCreateSessionLocked(sessionKey{agentID: agentID, sessionID: sessionID})
	sess.subscribers[client] = struct{}{}
	seq := sess.usageSeq
	b.mu.Unlock()
	return seq
}

func (b *Bridge) maybeEmitAgyTranscriptUsage(client *wsClient, cfg AgentConfig, sessionID string, usageSeqBefore uint64) {
	b.mu.Lock()
	sess := b.sessions[sessionKey{agentID: cfg.ID, sessionID: sessionID}]
	alreadySent := sess != nil && sess.usageSeq > usageSeqBefore
	startedByBridge := sess != nil && sess.startedByBridge
	b.mu.Unlock()
	if alreadySent {
		return
	}
	adapter := adapterForKind(cfg.Kind)
	used, modelID, ok := adapter.RecoverLoadedUsage(cfg, sessionID)
	if !ok || used <= 0 {
		return
	}
	size := adapter.ResolveSessionContextWindow(cfg, modelID, 0, used, startedByBridge)
	if size <= 0 {
		size = defaultAgyContextWindow
	}
	b.mu.Lock()
	if sess := b.sessions[sessionKey{agentID: cfg.ID, sessionID: sessionID}]; sess != nil {
		if sess.usageSeq == usageSeqBefore {
			sess.usage = &sessionUsage{Used: used, Size: size}
			if modelID != "" {
				sess.usageModel = modelID
			}
			sess.usageSeq++
		}
	}
	b.mu.Unlock()
	params, err := json.Marshal(&struct {
		AgentID   string         `json:"agentId"`
		SessionID string         `json:"sessionId"`
		Update    map[string]any `json:"update"`
	}{
		AgentID:   cfg.ID,
		SessionID: sessionID,
		Update: map[string]any{
			"sessionUpdate": "usage_update",
			"used":          used,
			"size":          size,
		},
	})
	if err != nil {
		return
	}
	wireMsg, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		Method:  "session/update",
		Params:  params,
	})
	if err != nil {
		return
	}
	client.trySend(wireMsg)
}

func (b *Bridge) getOrCreateSessionLocked(key sessionKey) *sessionState {
	sess, ok := b.sessions[key]
	if !ok {
		sess = &sessionState{
			startedByBridge: b.isSessionManagedLocked(key),
			subscribers:     make(map[*wsClient]struct{}),
			pendingPerms:    make(map[string]*pendingPermission),
		}
		b.sessions[key] = sess
	}
	return sess
}

func (b *Bridge) sendResult(client *wsClient, id jsontext.Value, result any) {
	if len(id) == 0 {
		return
	}
	raw, err := json.Marshal(result)
	if err != nil {
		b.sendError(client, id, -32603, "failed to encode response")
		return
	}
	b.sendRawResult(client, id, raw)
}

func (b *Bridge) sendRawResult(client *wsClient, id jsontext.Value, result jsontext.Value) {
	b.sendResponse(client, id, result, nil)
}

func (b *Bridge) sendError(client *wsClient, id jsontext.Value, code int, message string) {
	b.sendRPCError(client, id, &rpcError{Code: code, Message: message})
}

func (b *Bridge) sendRPCError(client *wsClient, id jsontext.Value, rpcErr *rpcError) {
	b.sendResponse(client, id, nil, rpcErr)
}

func (b *Bridge) sendResponse(client *wsClient, id jsontext.Value, result jsontext.Value, rpcErr *rpcError) {
	if len(id) == 0 {
		return
	}
	data, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		ID:      id,
		Result:  result,
		Error:   rpcErr,
	})
	if err != nil {
		return
	}
	client.trySend(data)
}

func extractSessionID(result jsontext.Value, fallback string) string {
	if len(result) > 0 && result.Kind() == '{' {
		var r struct {
			SessionID string `json:"sessionId"`
		}
		if json.Unmarshal(result, &r) == nil && r.SessionID != "" {
			return r.SessionID
		}
	}
	return fallback
}

func newPendingMCPSessionOwner() string {
	var buf [16]byte
	_, _ = rand.Read(buf[:])
	return "pending-" + hex.EncodeToString(buf[:])
}

func mergeSessionParams(ctx context.Context, params map[string]jsontext.Value, cfg AgentConfig, isNew bool, pendingOwnerID, envFactsBin string) error {
	// Fill defaultCwd on session/new and session/fork when omitted.
	if isNew && cfg.DefaultCwd != "" {
		if rawCwd, ok := params["cwd"]; !ok || len(rawCwd) == 0 || string(rawCwd) == "null" || string(rawCwd) == `""` {
			encoded, err := json.Marshal(cfg.DefaultCwd)
			if err != nil {
				return err
			}
			params["cwd"] = encoded
		}
	}

	var resolvedCwd string
	if rawCwd, ok := params["cwd"]; ok && len(rawCwd) > 0 && string(rawCwd) != "null" {
		_ = json.Unmarshal(rawCwd, &resolvedCwd)
	}
	if resolvedCwd == "" {
		resolvedCwd = cfg.DefaultCwd
	}

	// Merge configured mcpServers if not already present by name.
	if len(cfg.MCPServers) > 0 || params["mcpServers"] == nil {
		var existing []jsontext.Value
		if raw, ok := params["mcpServers"]; ok && len(raw) > 0 && string(raw) != "null" {
			if err := json.Unmarshal(raw, &existing); err != nil {
				return fmt.Errorf("invalid mcpServers parameter: %w", err)
			}
		}
		seen := make(map[string]bool, len(existing))
		for _, item := range existing {
			var named struct {
				Name string `json:"name"`
			}
			if json.Unmarshal(item, &named) == nil && named.Name != "" {
				seen[named.Name] = true
			}
		}
		var acpSessionID string
		// A fork's sessionId identifies the parent, not the new MCP client.
		// Newly created and forked sessions use a bridge-generated owner token
		// until bound to the returned sessionId.
		if isNew {
			acpSessionID = pendingOwnerID
		} else if rawSID, ok := params["sessionId"]; ok && len(rawSID) > 0 && string(rawSID) != "null" {
			_ = json.Unmarshal(rawSID, &acpSessionID)
		}
		for _, srv := range cfg.MCPServers {
			if seen[srv.Name] {
				continue
			}
			injected := srv
			if srv.Name == "mekugi-code-mode" && (resolvedCwd != "" || acpSessionID != "") {
				hasWorkdir := false
				hasSession := false
				for _, h := range srv.Headers {
					if strings.EqualFold(h.Name, "X-Mekugi-Workdir") || strings.EqualFold(h.Name, "X-Mekugi-Workdir-Base64") {
						hasWorkdir = true
					}
					if strings.EqualFold(h.Name, "X-Mekugi-Acp-Session") {
						hasSession = true
					}
				}
				if (resolvedCwd != "" && !hasWorkdir) || (acpSessionID != "" && !hasSession) {
					headers := make([]HTTPHeader, len(srv.Headers), len(srv.Headers)+2)
					copy(headers, srv.Headers)
					if resolvedCwd != "" && !hasWorkdir {
						// Keep the original header when HTTP can carry the exact path.
						header := HTTPHeader{Name: "X-Mekugi-Workdir", Value: resolvedCwd}
						if strings.TrimSpace(resolvedCwd) != resolvedCwd || strings.IndexFunc(resolvedCwd, func(r rune) bool { return r < ' ' || r > '~' }) >= 0 {
							header = HTTPHeader{Name: "X-Mekugi-Workdir-Base64", Value: base64.StdEncoding.EncodeToString([]byte(resolvedCwd))}
						}
						headers = append(headers, header)
					}
					if acpSessionID != "" && !hasSession {
						headers = append(headers, HTTPHeader{Name: "X-Mekugi-Acp-Session", Value: acpSessionID})
					}
					injected.Headers = headers
				}
			}
			encoded, err := json.Marshal(&injected)
			if err != nil {
				return err
			}
			existing = append(existing, encoded)
			seen[srv.Name] = true
		}
		if existing == nil {
			existing = []jsontext.Value{}
		}
		merged, err := json.Marshal(existing)
		if err != nil {
			return err
		}
		params["mcpServers"] = merged
	}

	// For agy agents, merge _meta.antigravity.{systemPrompt: {append}, autoReview}.
	var agyAppend string
	if cfg.Kind == "agy" {
		var parts []string
		if cfg.SystemPromptAppend != "" {
			parts = append(parts, cfg.SystemPromptAppend)
		}
		if isNew && resolvedCwd != "" {
			if environment := collectEnvironmentContext(ctx, envFactsBin, resolvedCwd); environment != "" {
				parts = append(parts, environment)
			}
		}
		agyAppend = strings.Join(parts, "\n\n")
	}
	if cfg.Kind == "agy" && (agyAppend != "" || cfg.AutoReview != nil) {
		meta := make(map[string]jsontext.Value)
		if rawMeta, ok := params["_meta"]; ok && len(rawMeta) > 0 && string(rawMeta) != "null" {
			if err := json.Unmarshal(rawMeta, &meta); err != nil {
				return fmt.Errorf("invalid _meta parameter: %w", err)
			}
		}
		agyMeta := make(map[string]jsontext.Value)
		if rawAgy, ok := meta["antigravity"]; ok && len(rawAgy) > 0 && string(rawAgy) != "null" {
			if err := json.Unmarshal(rawAgy, &agyMeta); err != nil {
				return fmt.Errorf("invalid _meta.antigravity parameter: %w", err)
			}
		}

		if agyAppend != "" {
			sysPrompt := make(map[string]jsontext.Value)
			if rawSP, ok := agyMeta["systemPrompt"]; ok && len(rawSP) > 0 && string(rawSP) != "null" {
				if err := json.Unmarshal(rawSP, &sysPrompt); err != nil {
					return fmt.Errorf("invalid _meta.antigravity.systemPrompt parameter: %w", err)
				}
			}
			combined := agyAppend
			if rawAppend, ok := sysPrompt["append"]; ok && len(rawAppend) > 0 && string(rawAppend) != "null" {
				var existingAppend string
				if err := json.Unmarshal(rawAppend, &existingAppend); err == nil && existingAppend != "" {
					if !strings.Contains(existingAppend, agyAppend) {
						combined = agyAppend + "\n\n" + existingAppend
					} else {
						combined = existingAppend
					}
				}
			}
			encodedAppend, err := json.Marshal(combined)
			if err != nil {
				return err
			}
			sysPrompt["append"] = encodedAppend
			encodedSP, err := json.Marshal(sysPrompt, json.Deterministic(true))
			if err != nil {
				return err
			}
			agyMeta["systemPrompt"] = encodedSP
		}

		if cfg.AutoReview != nil {
			if _, exists := agyMeta["autoReview"]; !exists {
				encodedAR, err := json.Marshal(*cfg.AutoReview)
				if err != nil {
					return err
				}
				agyMeta["autoReview"] = encodedAR
			}
		}

		encodedAgy, err := json.Marshal(agyMeta, json.Deterministic(true))
		if err != nil {
			return err
		}
		meta["antigravity"] = encodedAgy
		encodedMeta, err := json.Marshal(meta, json.Deterministic(true))
		if err != nil {
			return err
		}
		params["_meta"] = encodedMeta
	}

	return nil
}
