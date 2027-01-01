package launch

import (
	"cmp"
	"context"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	launchoptions "github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch/options"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessioncontrol"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	changes "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presets"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/preview"
	usagepresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/usage/presentation"
)

// nativeSessionConnection abstracts the frame stream and semantic operation
// transport consumed by nativeClient.
type nativeSessionConnection interface {
	Next() (sessionapi.NativeEvent, error)
	Send(ctx context.Context, target sessionapi.NativeTarget, operation sessionapi.NativeOperation) (sessionapi.NativeResult, error)
	requestPrediction(thread, turn string)
	Reconnect(ctx context.Context) (nativeSessionConnection, error)
	replacedDraftThread() string
	reloadSide() (string, string)
	Close() error
}

type directPendingServerRequest struct {
	id         jsontext.Value
	method     string
	threadID   string
	turnID     string
	itemID     string
	rawParams  jsontext.Value
	approval   *prompt.ApprovalView
	question   *prompt.CallView
	secret     bool
	shellGuard bool
}

// A fork retains item IDs from its source, but owns separate transcript rows.
type directItemKey struct{ thread, item string }

type directApprovalItemKey struct{ thread, turn, item string }

func (r *directPendingServerRequest) approvalItemKey() directApprovalItemKey {
	return directApprovalItemKey{r.threadID, r.turnID, r.itemID}
}

type directItemRecord struct {
	id                   string
	threadID             string
	turnID               string
	itemType             string
	seq                  uint64
	entry                activity.Entry
	sourceDetails        map[string]directSourceDetail
	output               string
	processID            string
	started              time.Time
	reasoningSummary     []string
	waitStarted          time.Time
	waitCompleted        time.Time
	completionActivityID string
	hookRunID            string
	asyncQuestion        *prompt.CallView
	uiTail               *directUITail
	followUpTail         string
	followUps            []sessionpresentation.FollowUp
	spilledText          string
	spilledMeta          string
}

type directThreadUsage struct {
	sessionapi.NativeUsage
	ContextTokens         uint64
	ContextWindow         uint64
	ContextEstimated      bool
	EstimatedCostUSD      float64
	CostKnown             bool
	CostPartial           bool
	OutputTokensPerSecond *float64
	WorkDurationMs        int64
	WorkKnown             bool
	WorkSince             time.Time
	LastResponse          time.Time
	LastCompleted         time.Time
	Roundtrips            uint64
	RoundtripsPartial     bool
	Turns                 uint64
	TokensKnown           bool
	UsagePartial          bool
}

type directWireUsage struct {
	Total struct {
		TotalTokens           uint64 `json:"totalTokens"`
		InputTokens           uint64 `json:"inputTokens"`
		OutputTokens          uint64 `json:"outputTokens"`
		CachedInputTokens     uint64 `json:"cachedInputTokens"`
		ReasoningOutputTokens uint64 `json:"reasoningOutputTokens"`
	} `json:"total"`
	Last struct {
		TotalTokens uint64 `json:"totalTokens"`
	} `json:"last"`
	ModelContextWindow    uint64   `json:"modelContextWindow"`
	ContextEstimated      bool     `json:"contextEstimated"`
	EstimatedCostUSD      *float64 `json:"estimatedCostUsd"`
	CostPartial           bool     `json:"costPartial"`
	OutputTokensPerSecond *float64 `json:"outputTokensPerSecond"`
	WorkDurationMs        *int64   `json:"workDurationMs"`
	WorkStartedAt         *int64   `json:"workStartedAt"`
	LastResponseAt        *int64   `json:"lastResponseAt"`
	LastCompletedAt       *int64   `json:"lastCompletedAt"`
	Turns                 uint64   `json:"turns"`
	Roundtrips            uint64   `json:"roundtrips"`
	RoundtripsPartial     bool     `json:"roundtripsPartial"`
	UsageUnavailable      bool     `json:"usageUnavailable"`
	UsagePartial          bool     `json:"usagePartial"`
}

func (c *directNativeConnection) nowTime() time.Time {
	if c.now != nil {
		return c.now()
	}
	return time.Now()
}

func (c *directNativeConnection) applyThreadUsageLocked(thread string, wire *directWireUsage) {
	if wire == nil {
		return
	}
	timestamp := func(seconds *int64) time.Time {
		if seconds == nil {
			return time.Time{}
		}
		return time.Unix(*seconds, 0)
	}
	u := directThreadUsage{
		NativeUsage: sessionapi.NativeUsage{
			TotalTokens:           wire.Total.TotalTokens,
			InputTokens:           wire.Total.InputTokens,
			OutputTokens:          wire.Total.OutputTokens,
			CachedInputTokens:     wire.Total.CachedInputTokens,
			ReasoningOutputTokens: wire.Total.ReasoningOutputTokens,
		},
		OutputTokensPerSecond: wire.OutputTokensPerSecond,
		ContextTokens:         wire.Last.TotalTokens,
		ContextWindow:         wire.ModelContextWindow,
		ContextEstimated:      wire.ContextEstimated,
		CostPartial:           wire.CostPartial,
		LastResponse:          timestamp(wire.LastResponseAt),
		LastCompleted:         timestamp(wire.LastCompletedAt),
		WorkSince:             timestamp(wire.WorkStartedAt),
		Roundtrips:            wire.Roundtrips,
		RoundtripsPartial:     wire.RoundtripsPartial,
		Turns:                 wire.Turns,
		TokensKnown:           !wire.UsageUnavailable,
		UsagePartial:          wire.UsagePartial,
	}
	if wire.EstimatedCostUSD != nil {
		u.EstimatedCostUSD, u.CostKnown = *wire.EstimatedCostUSD, true
	}
	if wire.WorkDurationMs != nil {
		u.WorkDurationMs, u.WorkKnown = *wire.WorkDurationMs, true
	}
	if c.threadUsage == nil {
		c.threadUsage = make(map[string]directThreadUsage)
	}
	c.threadUsage[thread] = u
}

func (u directThreadUsage) throughputLabel() string {
	if u.OutputTokensPerSecond == nil {
		return ""
	}
	return fmt.Sprintf("%.1f tok/s", *u.OutputTokensPerSecond)
}

type directNativeOptions struct {
	socket                string
	workspace             string
	launchCwd             string
	launchAddDirs         []string
	routerArgs            []string
	args                  []string
	resume                string
	profile               string
	requireCustomProvider bool
	yolo                  bool
	configArgs            []string
}

var directAttachmentSeq atomic.Uint64

// directNativeConnection connects the Go TUI directly to mekugi-app-server's
// Unix-socket WebSocket listener. Native server owners drive transcript,
// roster, command output, saved changes, and prompts; Go retains no session
// state machine or control loop.
type directNativeConnection struct {
	opts       directNativeOptions
	wire       *nativeAppServerWire
	attachment string
	attachID   uint64

	ctx       context.Context
	cancel    context.CancelFunc
	closeOnce sync.Once

	events chan sessionapi.NativeEvent
	errCh  chan error

	mu                       sync.Mutex
	closed                   bool
	revision                 uint64
	seq                      uint64
	nextHookSeq              uint64
	mainThread               string
	hookReviews              []directHookReview
	pendingForkPrompt        string
	ownerThread              string
	unsubmittedStart         map[string]any
	draftPermissions         directDraftPermissions
	replacedUnsubmitted      string
	displayedThread          string
	inputThread              string
	sideThread               string
	sideFirstTurn            string
	activeTurnSince          time.Time
	sideTurnSince            time.Time
	mainTurnStatus           sessionpresentation.Label
	sideTurnStatus           sessionpresentation.Label
	sideReplaceTask          composer.Draft
	sideModel                string
	sideEffort               string
	btwThread                string
	btwMainThread            string
	btw                      conversation.SideAnswer
	btwTail                  *directUITail
	btwCompletedAnswer       string
	btwRunning               bool
	workspace                string
	title                    string
	model                    string
	modelProvider            string
	capabilities             map[string]bool
	effort                   string
	effortBeforePersistent   map[string]string
	cachedModelsByThread     map[string][]directWireModel
	tier                     string
	permissionProfile        string
	remoteWriteGuard         *bool
	approvalPolicy           string
	approvalsReviewer        string
	sandboxPolicy            string
	instructionSources       []string
	busy                     bool
	activeTurn               string
	sideActiveTurn           string
	inputTurnStarts          []*directInputTurnStart
	firstInputs              map[string]directFirstInput
	archived                 bool
	threadUsage              map[string]directThreadUsage
	threadSkills             map[string]activity.SkillSet
	threadSkillReads         map[string]activity.SkillSet
	rateLimits               *[2]*sessionpresentation.CaptionLimit
	sideRateLimits           *[2]*sessionpresentation.CaptionLimit
	cachedAccount            *directStatusAccount
	cachedAccountReady       bool
	cachedRequiresOpenaiAuth bool
	cachedAccountErr         string
	cachedRateLimits         *directRateLimitsResponse
	cachedLimitsErr          string
	prediction               directPrediction
	feedbackText             string
	feedbackAlert            bool
	feedbackRev              uint64
	retryNotices             map[string]directRetryNotice
	btwRetrying              bool

	items         map[string][]*directItemRecord
	itemsByID     map[directItemKey]*directItemRecord
	itemApprovals map[directApprovalItemKey]string
	agentWaits    map[string]directAgentWaitTurn
	mainOutput    []activity.OutputResult
	agentOutput   []activity.OutputResult

	family              *sessionapi.Family
	threadCallers       map[string]string
	threadMeta          map[string]directThreadMeta
	subscribedChildren  map[string]bool
	displayGen          uint64
	displayPending      chan struct{}
	review              *changes.ReviewView
	reviewScope         string
	reviewFiles         map[string]*changes.File
	reviewRev           uint64
	reviewThread        string
	reviewPending       chan struct{}
	rosterCountsPending chan struct{}
	threadNetCounts     map[string]diffmodel.Counts
	rosterCounts        map[string]diffmodel.Counts // Native author thread IDs, independent of the selected transcript.
	editReceipts        map[nativeEditItem]nativeEditReceipt
	receiptQueue        map[nativeEditItem]struct{}
	receiptPending      chan struct{}
	mainQueue           directQueueState
	away                directAwayState
	sideQueue           directQueueState
	queueRead           uint64
	steerTurns          map[directSteerTurnID]*directSteerTurn
	resumeView          *sessionpresentation.ResumeView
	requests            map[string]*directPendingServerRequest
	requestOrder        []string
	asyncQuestionRefs   map[directItemKey]directQuestionRef
	details             *sessionapi.NativeDetails
	detailSeq           uint64
	processRefresh      uint64
	processLists        map[string]bool
	processStarted      map[string]time.Time
	now                 func() time.Time
	panel               *sessionpresentation.PanelView
	panelKind           string
	panelSeq            uint64
	processes           []sessionpresentation.Process
	live                []preview.Preview
	liveDirty           bool
	liveHidden          bool
	interruptLocked     bool
	predictionsDisabled bool
	preferences         jsontext.Value
	inputHistory        []composer.HistoryEntry
	inputHistoryRev     uint64
	focused             bool
	menu                *sessionpresentation.MenuView
	menuSeq             uint64
	quitOffer           directQuitWork
	settingsMenuThread  string
	completionTarget    conversation.EditorTarget
	dismissedComp       completion.Target
	presetCatalog       *[10]presets.Slot
	presetFlow          *presets.Flow
	skillsCwd           string
	skillsLoaded        bool
	skills              []completion.Choice
	skillsGen           uint64
	skillManager        *directSkillManager
	copyChoices         []copyChoice
	rewind              *directRewindMenu
	effectSeq           uint64
	effects             []sessionapi.NativeEffect
}

func (launch appServerLaunch) nativeOptions(socket, workspace string, routerArgs, args []string, profile string, options launchoptions.Config) directNativeOptions {
	if launch.cwd != "" {
		workspace = resolveLaunchPath(workspace, launch.cwd)
		launch.cwd = workspace
	}
	return directNativeOptions{
		socket:                socket,
		workspace:             workspace,
		launchCwd:             launch.cwd,
		launchAddDirs:         launch.addDirs,
		routerArgs:            slices.Clone(routerArgs),
		args:                  slices.Clone(args),
		resume:                launch.resume,
		profile:               profile,
		requireCustomProvider: options.RequireCustomProvider,
		yolo:                  launch.yolo,
		configArgs:            nativeAppServerArgs(launch.args),
	}
}

func newDirectNativeConnection(ctx context.Context, opts directNativeOptions, restore *directReconnectState) (*directNativeConnection, error) {
	wire, err := dialNativeAppServer(ctx, opts.socket)
	if err != nil {
		return nil, err
	}
	connCtx, cancel := context.WithCancel(context.Background())
	attachID := directAttachmentSeq.Add(1)
	c := &directNativeConnection{
		opts:                opts,
		wire:                wire,
		attachment:          fmt.Sprintf("direct-%d", attachID),
		attachID:            attachID,
		ctx:                 connCtx,
		cancel:              cancel,
		errCh:               make(chan error, 1),
		displayPending:      make(chan struct{}, 1),
		reviewPending:       make(chan struct{}, 1),
		receiptPending:      make(chan struct{}, 1),
		rosterCountsPending: make(chan struct{}, 1),
		workspace:           opts.workspace,
		items:               make(map[string][]*directItemRecord),
		itemsByID:           make(map[directItemKey]*directItemRecord),
		firstInputs:         make(map[string]directFirstInput),
		threadCallers:       make(map[string]string),
		threadMeta:          make(map[string]directThreadMeta),
		subscribedChildren:  make(map[string]bool),
		threadUsage:         make(map[string]directThreadUsage),
		requests:            make(map[string]*directPendingServerRequest),
		focused:             true,
	}

	var pending []appserver.Message
	if restore == nil {
		c.events = make(chan sessionapi.NativeEvent, 64)
		err = c.bootstrap(ctx)
	} else {
		pending, err = c.recoverAttachment(ctx, *restore)
	}
	if err != nil {
		_ = c.Close()
		return nil, err
	}
	c.mu.Lock()
	if c.events == nil {
		c.events = make(chan sessionapi.NativeEvent, 64)
	}
	if c.revision == 0 {
		c.publishLocked()
	}
	c.mu.Unlock()
	if restore != nil {
		c.scheduleThreadAuxiliary(c.mainThread)
	}
	go c.eventLoop(pending)
	go c.reviewLoop()
	go c.receiptLoop()
	go c.rosterCountsLoop()
	go c.displayLoop()
	return c, nil
}

func (c *directNativeConnection) bootstrap(ctx context.Context) error {
	targetResume := c.opts.resume
	switch targetResume {
	case "--pick":
		return c.openResumePicker(ctx)
	case "--last":
		listParams := map[string]any{
			"limit": 1, "modelProviders": []string{}, "archived": false,
			"currentAccountOnly": true, "sortKey": "updated_at",
		}
		if c.opts.workspace != "" {
			listParams["cwd"] = c.opts.workspace
		}
		var listed struct {
			Data []struct {
				ID string `json:"id"`
			} `json:"data"`
		}
		if err := c.wire.Call(ctx, "thread/list", listParams, &listed); err != nil {
			return fmt.Errorf("list threads for resume --last: %w", err)
		}
		if len(listed.Data) == 0 {
			return errors.New("no saved threads available to resume")
		}
		targetResume = listed.Data[0].ID
	}

	if targetResume != "" {
		return c.resumeThread(ctx, targetResume)
	}
	return c.startFreshThread(ctx, c.newThreadParams())
}

func (c *directNativeConnection) familyParams() map[string]any {
	if c.opts.profile == "" && !c.opts.requireCustomProvider {
		return nil
	}
	env := make(map[string]string)
	for _, entry := range serverEnvironment(os.Environ()) {
		if k, v, ok := strings.Cut(entry, "="); ok && k != "" {
			env[k] = v
		}
	}
	family := map[string]any{
		"environment": env,
	}
	if c.opts.profile != "" {
		family["profile"] = c.opts.profile
	}
	if c.opts.requireCustomProvider {
		family["requireCustomProvider"] = true
	}
	return family
}

func (c *directNativeConnection) newThreadParams() map[string]any {
	params := map[string]any{
		"cwd": c.opts.workspace,
	}
	if len(c.opts.launchAddDirs) != 0 {
		params["runtimeWorkspaceRoots"] = c.opts.workspaceRoots(c.opts.workspace)
	}
	if cfg := parseDirectConfigOverrides(c.opts.configArgs); len(cfg) > 0 {
		params["config"] = cfg
	}
	if c.opts.yolo {
		params["approvalPolicy"] = "never"
		params["sandbox"] = "danger-full-access"
	}
	if family := c.familyParams(); family != nil {
		params["family"] = family
	}
	return params
}

func (c *directNativeConnection) startFreshThread(ctx context.Context, params map[string]any) error {
	var resp directThreadStartResponse
	if err := c.wire.Call(ctx, "thread/start", params, &resp); err != nil {
		return fmt.Errorf("start native thread: %w", err)
	}
	reviews, reviewErr := c.loadHookReviews(ctx, &resp)
	c.mu.Lock()
	c.applyThreadBootstrapLocked(resp)
	c.setHookReviewsLocked(reviews, reviewErr)
	if len(resp.Thread.Turns) == 0 {
		c.unsubmittedStart = params
		c.draftPermissions = directDraftPermissions{
			initial: directDraftPermissionScope{c.workspace, c.permissionProfile},
			sandbox: c.sandboxPolicy,
		}
		if resp.ActivePermissionProfile != nil {
			c.draftPermissions.extends = resp.ActivePermissionProfile.Extends
		}
	}
	c.publishLocked()
	c.mu.Unlock()
	c.scheduleThreadAuxiliary(resp.Thread.ID)
	return nil
}

func (c *directNativeConnection) resumeParams(threadID string) map[string]any {
	params := map[string]any{"threadId": threadID}
	// Native history restores mutable thread settings, but not these
	// invocation-scoped guard and hook trust choices.
	config := parseDirectConfigOverrides(c.opts.configArgs)
	maps.DeleteFunc(config, func(key string, _ any) bool {
		return key != "features.shell_guard" && key != "bypass_hook_trust"
	})
	if len(config) != 0 {
		params["config"] = config
	}
	if family := c.familyParams(); family != nil {
		params["family"] = family
	}
	return params
}

func (c *directNativeConnection) resumeThread(ctx context.Context, threadID string) error {
	params := c.resumeParams(threadID)
	workspace := c.opts.launchCwd
	if workspace != "" {
		params["cwd"] = workspace
	}
	if len(c.opts.launchAddDirs) != 0 {
		if workspace == "" {
			var read struct {
				Thread struct {
					Cwd string `json:"cwd"`
				} `json:"thread"`
			}
			if err := c.wire.Call(ctx, "thread/read", map[string]string{"threadId": threadID}, &read); err != nil {
				return fmt.Errorf("read workspace for thread %s: %w", threadID, err)
			}
			workspace = read.Thread.Cwd
			if !filepath.IsAbs(workspace) {
				return fmt.Errorf("cannot add workspace directories: thread %s has no absolute working directory", threadID)
			}
		}
		params["runtimeWorkspaceRoots"] = c.opts.workspaceRoots(workspace)
	}
	// Forward only invocation overrides, not the launch workspace or resolved
	// server defaults. Missing fields remain eligible for native restoration.
	overrides := appServerResumeConfig(c.opts.configArgs, nil)
	if config, ok := params["config"].(map[string]any); ok {
		maps.Copy(overrides, config)
	}
	for configKey, wireKey := range map[string]string{
		"model": "model", "model_provider": "modelProvider", "service_tier": "serviceTier",
	} {
		if value, explicit := overrides[configKey]; explicit {
			params[wireKey] = value
			delete(overrides, configKey)
		}
	}
	if len(overrides) != 0 {
		params["config"] = overrides
	}
	if c.opts.yolo {
		params["approvalPolicy"] = "never"
		params["sandbox"] = "danger-full-access"
	}
	return c.attachResumedThread(ctx, threadID, params)
}

func (opts directNativeOptions) workspaceRoots(workspace string) []string {
	roots := make([]string, 1, 1+len(opts.launchAddDirs))
	roots[0] = workspace
	for _, dir := range opts.launchAddDirs {
		roots = append(roots, resolveLaunchPath(workspace, dir))
	}
	return roots
}

func resolveLaunchPath(workspace, path string) string {
	if filepath.IsAbs(path) {
		return filepath.Clean(path)
	}
	return filepath.Join(workspace, path)
}

func (c *directNativeConnection) attachResumedThread(ctx context.Context, threadID string, params map[string]any) error {
	var resp directThreadStartResponse
	if err := c.wire.Call(ctx, "thread/resume", params, &resp); err != nil {
		return fmt.Errorf("resume native thread %s: %w", threadID, err)
	}
	reviews, reviewErr := c.loadHookReviews(ctx, &resp)
	c.mu.Lock()
	c.applyThreadBootstrapLocked(resp)
	c.setHookReviewsLocked(reviews, reviewErr)
	c.hydrateThreadTurnsLocked(resp.Thread.ID, resp.Thread.Turns)
	c.publishLocked()
	c.mu.Unlock()
	c.scheduleThreadAuxiliary(resp.Thread.ID)
	return nil
}

func (c *directNativeConnection) scheduleThreadAuxiliary(threadID string) {
	if threadID == "" || c.events == nil {
		return
	}
	go func() {
		c.refreshInputHistory(c.ctx, threadID)
		c.refreshAuxiliary(c.ctx, threadID)
		c.requestChanges("")
		c.requestRosterCounts()
	}()
}

type directThreadMeta struct {
	followUps    []sessionpresentation.FollowUp
	parent       string
	cwd          string
	model        string
	effort       string
	tier         string
	loaded       bool
	hasSettings  bool
	activity     string
	activityLive bool
	childTurn    directChildTurn
}

type directChildTurn struct {
	id     string
	status sessionpresentation.Label
}

func (c *directNativeConnection) observeThreadMetaLocked(threadID string, th directWireThread, model, effort, tier, cwd string, markLoaded bool) {
	if threadID == "" {
		return
	}
	if c.threadMeta == nil {
		c.threadMeta = make(map[string]directThreadMeta)
	}
	meta := c.threadMeta[threadID]
	meta.parent = cmp.Or(th.ParentThreadID, meta.parent)
	if resolvedCwd := cmp.Or(cwd, th.Cwd); resolvedCwd != "" {
		meta.cwd = resolvedCwd
	}
	resolvedModel := cmp.Or(model, th.Model)
	resolvedEffort := cmp.Or(effort, th.ReasoningEffort)
	resolvedTier := cmp.Or(tier, th.ServiceTier)
	if resolvedModel != "" || resolvedEffort != "" || resolvedTier != "" {
		meta.model = cmp.Or(resolvedModel, meta.model)
		meta.effort = resolvedEffort
		meta.tier = resolvedTier
		meta.hasSettings = true
	}
	if markLoaded {
		meta.loaded = true
	}
	c.threadMeta[threadID] = meta
}

func (c *directNativeConnection) workspaceForThreadLocked(threadID string) string {
	if threadID != "" && threadID != c.mainThread {
		if cwd := c.threadMeta[threadID].cwd; cwd != "" {
			return cwd
		}
	}
	return c.workspace
}

func (c *directNativeConnection) signalDisplayLocked() {
	if c.displayPending == nil {
		return
	}
	select {
	case c.displayPending <- struct{}{}:
	default:
	}
}

func (c *directNativeConnection) applyThreadBootstrapLocked(response directThreadStartResponse) {
	threadID, cwd, name := response.Thread.ID, cmp.Or(response.Cwd, response.Thread.Cwd), response.Thread.Name
	model, effort, tier := response.Model, response.ReasoningEffort, response.ServiceTier
	c.unsubmittedStart = nil
	c.pendingForkPrompt = ""
	previousThread, previousWorkspace := c.mainThread, c.workspace
	if c.mainThread != threadID {
		c.resetPredictionLocked("")
		c.activeTurn = ""
		c.mainTurnStatus = sessionpresentation.Label{}
		c.busy = c.sideActiveTurn != ""
		c.archived = false
		c.title = name
		c.modelProvider = ""
		c.rateLimits = new([2]*sessionpresentation.CaptionLimit)
		c.cachedAccount = nil
		c.cachedAccountReady = false
		c.cachedRequiresOpenaiAuth = false
		c.cachedAccountErr = ""
		c.cachedRateLimits = nil
		c.cachedLimitsErr = ""
		c.effort = ""
		c.tier = ""
		c.family, c.review, c.reviewFiles = nil, nil, nil
		c.reviewThread, c.editReceipts, c.rosterCounts = "", nil, nil
		c.threadNetCounts = nil
		c.mainQueue = directQueueState{}
		c.away = directAwayState{}
		c.processes = nil
		c.processLists = nil
		c.processStarted = nil
		if c.details != nil && c.details.View.Processes {
			c.details = nil
		}
		c.presetCatalog = nil
		c.clearMenuLocked()
		c.dismissedComp = completion.Target{}
		c.displayGen++
		// One-off stays attached even when Main moves to another family.
		for id := range c.threadMeta {
			if id != c.sideThread {
				delete(c.threadMeta, id)
			}
		}
		if len(c.subscribedChildren) > 0 {
			c.signalDisplayLocked()
		}
	}
	c.mainThread = threadID
	c.capabilities = response.Thread.Capabilities
	c.ownerThread = ""
	if directInput := response.Thread.CanAcceptDirectInput; directInput != nil && !*directInput {
		c.ownerThread = response.Thread.ParentThreadID
	}
	c.displayedThread = threadID
	c.inputThread = threadID
	c.observeThreadMetaLocked(threadID, response.Thread, model, effort, tier, cwd, true)
	c.applyThreadUsageLocked(threadID, response.Thread.TokenUsage)
	c.observeThreadSkillsLocked(threadID, response.Thread.Extra.Skills)
	if cwd != "" {
		c.workspace = cwd
	}
	if threadID != previousThread || c.workspace != previousWorkspace {
		c.loadTerminalPreferencesLocked()
	}
	c.permissionProfile = ""
	c.remoteWriteGuard = response.RemoteWriteGuard
	c.approvalPolicy = directApprovalLabel(response.ApprovalPolicy)
	c.approvalsReviewer = response.ApprovalsReviewer
	c.sandboxPolicy = response.Sandbox.Type
	c.instructionSources = response.InstructionSources
	if response.ActivePermissionProfile != nil {
		c.permissionProfile = response.ActivePermissionProfile.ID
	}
	if name != "" {
		c.title = name
	}
	if model != "" {
		c.model = model
	}
	if response.ModelProvider != "" {
		c.modelProvider = response.ModelProvider
	}
	if effort != "" {
		c.effort = effort
		c.rememberEffortBeforePersistentLocked(threadID, effort)
	}
	if tier != "" {
		c.tier = tier
	}
	c.threadCallers[threadID] = "/root"
	c.resumeView = nil
	if turns := response.Thread.Turns; len(turns) != 0 {
		last := turns[len(turns)-1]
		if last.Status == "inProgress" {
			c.setActiveInputTurnLocked(threadID, last.ID, last.StartedAt)
		} else if c.activeTurn == "" {
			c.mainTurnStatus = directFinishedTurnStatus(last.Status, last.DurationMS)
			if last.Status == "completed" {
				c.resetPredictionLocked(last.ID)
			}
		}
	}
}

func (c *directNativeConnection) refreshAuxiliary(ctx context.Context, threadID string) {
	if threadID == "" {
		return
	}
	_ = c.requestAwayMode(ctx, threadID, "read")
	c.refreshSubtree(ctx, threadID)
	c.refreshQueue(ctx, threadID)
	_ = c.refreshRateLimits(ctx, threadID)
}

func (c *directNativeConnection) Next() (sessionapi.NativeEvent, error) {
	select {
	case ev, ok := <-c.events:
		if ok {
			return ev, nil
		}
		return sessionapi.NativeEvent{}, c.terminalError()
	default:
	}
	select {
	case ev, ok := <-c.events:
		if ok {
			return ev, nil
		}
		return sessionapi.NativeEvent{}, c.terminalError()
	case err := <-c.errCh:
		select {
		case ev, ok := <-c.events:
			if ok {
				select {
				case c.errCh <- err:
				default:
				}
				return ev, nil
			}
		default:
		}
		return sessionapi.NativeEvent{}, err
	}
}

func (c *directNativeConnection) terminalError() error {
	select {
	case err := <-c.errCh:
		return err
	default:
		return io.EOF
	}
}

func (c *directNativeConnection) Close() error {
	var err error
	c.closeOnce.Do(func() {
		c.cancel()
		err = c.wire.Close()
	})
	return err
}

func (c *directNativeConnection) finish(err error) {
	// Next drains frames before the exit signal. Stop publishing now, but
	// leave the wire open for the terminal's final draft and preference RPCs.
	c.mu.Lock()
	c.closed = true
	c.mu.Unlock()
	select {
	case c.errCh <- err:
	default:
	}
}

func (c *directNativeConnection) eventLoop(pending []appserver.Message) {
	defer func() {
		c.mu.Lock()
		c.closed = true
		close(c.events)
		c.mu.Unlock()
	}()
	for _, msg := range pending {
		if c.ctx.Err() != nil {
			return
		}
		c.handleServerMessage(msg)
	}
	for {
		select {
		case <-c.ctx.Done():
			return
		case msg, ok := <-c.wire.Events():
			if !ok {
				select {
				case c.errCh <- cmp.Or(c.wire.readError(), io.EOF):
				default:
				}
				return
			}
			c.handleServerMessage(msg)
		}
	}
}

func (c *directNativeConnection) publishLocked() {
	if c.closed || c.events == nil {
		return
	}
	c.revision++
	ev := c.buildEventLocked()
	select {
	case c.events <- ev:
	default:
		select {
		case <-c.events:
		default:
		}
		select {
		case c.events <- ev:
		default:
		}
	}
}

func (c *directNativeConnection) buildEventLocked() sessionapi.NativeEvent {
	displayed := c.displayedThread
	if displayed == "" {
		displayed = c.mainThread
	}
	input := c.inputThread
	if input == "" {
		input = c.mainThread
	}
	queue := c.mainQueue
	quota := c.rateLimits
	if input == c.sideThread && input != "" {
		queue = c.sideQueue
		quota = c.sideRateLimits
	}
	mainCaller := c.threadCallers[c.mainThread]
	if mainCaller == "" {
		mainCaller = "/root"
	}
	displayedCaller := c.threadCallers[displayed]
	if displayedCaller == "" {
		displayedCaller = mainCaller
	}
	inputCaller := c.threadCallers[input]
	if inputCaller == "" {
		inputCaller = mainCaller
	}
	var sideThread sessionpresentation.Thread
	if c.sideThread != "" {
		sideThread = sessionpresentation.Thread{ID: c.sideThread, Caller: sessionpresentation.SideCaller}
	}

	mainUsage := c.threadUsage[c.mainThread]
	displayedUsage := c.threadUsage[displayed]
	captionCtxTokens := mainUsage.ContextTokens
	captionCtxWindow := mainUsage.ContextWindow
	captionCtxEstimated := mainUsage.ContextEstimated
	if displayed == c.sideThread || displayedUsage.ContextWindow > 0 || displayedUsage.ContextTokens > 0 {
		captionCtxTokens = displayedUsage.ContextTokens
		captionCtxWindow = displayedUsage.ContextWindow
		captionCtxEstimated = displayedUsage.ContextEstimated
	}
	var captionItems []presentation.Item
	captionModel, captionEffort, captionTier := c.model, c.effort, c.tier
	displayedWorkspace := c.workspaceForThreadLocked(displayed)
	switch {
	case displayed == c.sideThread && c.sideThread != "":
		captionModel, captionEffort = c.sideModel, c.sideEffort
	case displayed != "" && displayed != c.mainThread:
		if meta, ok := c.threadMeta[displayed]; ok && meta.hasSettings {
			captionModel = cmp.Or(meta.model, c.model)
			captionEffort = meta.effort
			captionTier = meta.tier
		}
	}
	if c.modelProvider == geminiWebProvider && displayed == c.mainThread {
		if m, ok := findWireModel(c.cachedModelsByThread[displayed], captionModel); ok {
			captionModel = cmp.Or(m.DisplayName, captionModel)
		}
	}
	if label := displayedUsage.throughputLabel(); label != "" {
		captionItems = append(captionItems, presentation.Item{
			ID:   usagepresentation.Throughput.ID,
			Text: label,
		})
	}

	composerStatus := c.mainTurnStatus
	since := c.activeTurnSince
	turnID := c.activeTurnForLocked(displayed)
	displayedMeta := c.threadMeta[displayed]
	childDisplayed := displayed != c.mainThread && displayed != c.sideThread
	switch {
	case childDisplayed:
		composerStatus = displayedMeta.childTurn.status
		since = composerStatus.Started
		if composerStatus.Running {
			turnID = displayedMeta.childTurn.id
		}
	case displayed == c.sideThread && displayed != "":
		composerStatus, since = c.sideTurnStatus, c.sideTurnSince
	}
	if turnID != "" {
		wait := c.agentWaitTimingLocked(displayed, turnID, since)
		label := cmp.Or(displayedMeta.activity, "Working")
		if notice := c.retryNotices[displayed]; notice.turnID == turnID {
			label = notice.text
		} else if !wait.Since.IsZero() && !strings.HasPrefix(label, "Waiting for ") {
			label = "Waiting for agents"
		}
		composerStatus = sessionpresentation.Label{Text: label, Running: true, Started: since, Wait: wait}
	}
	pending := conversation.PendingView{
		CanSteer: c.activeTurnForLocked(input) != "" && len(queue.waiting) > 0,
		Waiting:  c.pendingSteersLocked(input),
		Queued:   slices.Clone(queue.pending),
	}
	if len(pending.Waiting) != 0 {
		pending.Reason = conversation.Steering
	}
	view := sessionpresentation.View{
		DisplayedWorkspace: displayedWorkspace,
		Info: sessionpresentation.MainInfo{
			Workspace:      c.workspace,
			Skills:         c.loadedSkillsLocked(c.mainThread),
			Title:          c.title,
			BackendVersion: c.wire.UserAgent(),
			Caller:         mainCaller,
		},
		Resume:    c.resumeView,
		Menu:      cloneMenuView(c.menu),
		Panel:     c.panelViewLocked(),
		Version:   sessionpresentation.Version{Attachment: c.attachID, Revision: c.revision},
		Main:      sessionpresentation.Thread{ID: c.mainThread, Caller: mainCaller},
		Displayed: sessionpresentation.Thread{ID: displayed, Caller: displayedCaller},
		Input:     sessionpresentation.Thread{ID: input, Caller: inputCaller},
		Status: sessionpresentation.MainStatus{
			State: sessionpresentation.Label{
				Text:    c.statusTextLocked(),
				Running: c.busy,
			},
			Session:   composerStatus,
			Composer:  composerStatus,
			Away:      c.away.Enabled,
			Processes: len(c.processes),
			Animating: c.busy || composerStatus.Running || len(c.processes) > 0,
		},
		Caption: sessionpresentation.Caption{
			Model:            captionModel,
			Effort:           captionEffort,
			Tier:             captionTier,
			ContextTokens:    captionCtxTokens,
			ContextWindow:    captionCtxWindow,
			ContextKnown:     captionCtxWindow > 0,
			ContextEstimated: captionCtxEstimated,
			InputTokens:      displayedUsage.InputTokens,
			OutputTokens:     displayedUsage.OutputTokens,
			UsagePartial:     displayedUsage.UsagePartial,
			Cost:             displayedUsage.EstimatedCostUSD,
			CostKnown:        displayedUsage.CostKnown,
			CostPartial:      displayedUsage.CostPartial,
			Items:            captionItems,
			Limits:           directCaptionLimits(quota),
		},
		Pending:   pending,
		FollowUps: c.availableFollowUpsLocked(input),
		Draft: conversation.DraftView{
			Available:  c.mainThread != "" && c.resumeView == nil,
			Prediction: c.prediction.text,
		},
		Interrupt:          sessioncontrol.InterruptTarget{Thread: input, Turn: c.activeTurnForLocked(input)},
		InterruptAvailable: c.busy || c.btwRunning,
		SideThread:         sideThread,
		BTWRunning:         c.btwRunning,
	}
	if childDisplayed {
		view.ReadOnly = sessionpresentation.ChildDisplayed
	}
	if c.feedbackText != "" {
		view.Status.SetFeedback(sessionpresentation.Label{Text: c.feedbackText, Alert: c.feedbackAlert}, c.feedbackRev)
	}
	if c.sideThread != "" {
		view.Side = &sessionpresentation.SideToken{
			ID: 1, Key: c.sideThread, Label: "One-off", Skills: c.loadedSkillsLocked(c.sideThread),
		}
	}
	if c.btwThread != "" {
		view.BTW = &conversation.SideView{
			Key:       c.btwThread,
			ID:        c.btw.ID,
			Question:  c.btw.Question,
			History:   slices.Clone(c.btw.History),
			Status:    c.btw.Status,
			Answer:    slices.Clone(c.btw.Answer),
			Alert:     c.btw.Alert,
			Truncated: c.btw.Truncated,
		}
		if c.btwTail != nil {
			view.BTW.DraftView = c.btwTail.View
		}
	}

	var approvals []prompt.ApprovalView
	for _, review := range c.hookReviews {
		approvals = append(approvals, review.view)
	}
	var questions []prompt.CallView
	for _, id := range c.requestOrder {
		req := c.requests[id]
		if req == nil {
			continue
		}
		if req.approval != nil {
			approvals = append(approvals, *req.approval)
		}
		if c.questionAvailableLocked(req) {
			questions = append(questions, *req.question)
		}
	}

	mainPub := c.publicationForThreadLocked(c.mainThread)
	agentsPub := mainPub
	if displayed != c.mainThread {
		agentsPub = c.publicationForThreadLocked(displayed)
	}
	var family *sessionapi.Family
	if c.family != nil {
		cp := *c.family
		cp.Agents = &activity.Publication{
			Roster: agentsPub.Roster, LineCounts: agentsPub.LineCounts, NetCounts: agentsPub.NetCounts,
		}
		cp.Status = sessionpresentation.Label{Text: c.statusTextLocked(), Running: c.busy}
		if c.rosterCounts != nil {
			counts := make(map[string]diffmodel.Counts, len(c.rosterCounts))
			for _, row := range cp.Agents.Roster {
				if count, ok := c.rosterCounts[row.Agent.Thread]; ok {
					counts[row.Agent.Name] = count
				}
			}
			cp.Agents.LineCounts = counts
		}
		family = &cp
	}

	var liveScope preview.Scope
	if c.liveDirty && displayedWorkspace != "" {
		threads := map[string]bool{displayed: true}
		if family != nil && family.Root == displayed {
			for _, thread := range family.Threads {
				threads[thread] = true
			}
		}
		liveScope = preview.Scope{
			Workspaces: map[string]map[string]bool{displayedWorkspace: threads},
		}
	}

	var review *changes.ReviewView
	if c.reviewThread == displayed {
		review = c.review
	}
	predictionTurn := ""
	if !c.prediction.pending && !c.prediction.attempted && c.predictionAllowedLocked(c.mainThread, c.prediction.turn) {
		predictionTurn = c.prediction.turn
	}
	frame := sessionapi.NativeFrame{
		Processes:         slices.Clone(c.processes),
		Questions:         questions,
		Approvals:         approvals,
		View:              view,
		Main:              mainPub,
		Agents:            agentsPub,
		Family:            family,
		Review:            review,
		Live:              slices.Clone(c.live),
		LiveScope:         liveScope,
		Details:           c.details,
		MainOutput:        slices.Clone(c.mainOutput),
		AgentOutput:       slices.Clone(c.agentOutput),
		Effects:           slices.Clone(c.effects),
		CompletionTarget:  c.completionTarget,
		CompletionCatalog: c.skillsGen,
		Facts: sessionapi.NativeSessionFacts{
			History:         c.inputHistory,
			HistoryRevision: c.inputHistoryRev,
			Preferences:     c.preferences,
			Usage:           mainUsage.NativeUsage,
			Archived:        c.archived,
			PredictionTurn:  predictionTurn,
			ActionRequired:  len(approvals) > 0 || len(questions) > 0,
			Busy:            c.busy,
		},
	}
	return sessionapi.NativeEvent{
		Attachment: c.attachment,
		Frame:      frame,
	}
}

type directRetryNotice struct {
	threadID string
	turnID   string
	text     string
}

func (c *directNativeConnection) statusTextLocked() string {
	for _, id := range []string{cmp.Or(c.displayedThread, c.mainThread), c.mainThread, c.sideThread} {
		if notice, ok := c.retryNotices[id]; ok && notice.text != "" {
			return notice.text
		}
	}
	if c.busy {
		return "Working"
	}
	if c.mainThread == "" {
		return "Connecting…"
	}
	return "Ready"
}

func (c *directNativeConnection) activeTurnForLocked(threadID string) string {
	switch threadID {
	case "", c.mainThread:
		return c.activeTurn
	case c.sideThread:
		return c.sideActiveTurn
	default:
		return ""
	}
}

func (c *directNativeConnection) publicationForThreadLocked(threadID string) *activity.Publication {
	records := c.items[threadID]
	entries := make([]activity.Entry, 0, len(records))
	var replies agentReplyProjection
	var pendingApprovals map[directApprovalItemKey]bool
	for _, req := range c.requests {
		if req.approval != nil && req.threadID == threadID && req.itemID != "" {
			if pendingApprovals == nil {
				pendingApprovals = make(map[directApprovalItemKey]bool)
			}
			pendingApprovals[req.approvalItemKey()] = true
		}
	}
	var lastSeq uint64
	if pending, ok := c.firstInputs[threadID]; ok {
		entries = append(entries, pending.entry)
		lastSeq = pending.entry.Seq
	}
	for _, rec := range records {
		entry := rec.entry
		replies.correlate(rec, entries, &entry)
		// Records replace published slices on write. Only detach values here
		// when decorating a command or edit for this particular frame.
		last := len(entry.Values) - 1
		batchExit := rec.itemType == "commandExecution" && last > 0 && entry.Values[last].BatchExit
		if batchExit {
			// Keep the invocation's outcome, timing, approval, output, and captured changes
			// on its final step without painting a synthetic combined-output row.
			batch := rec.entry.Values[last]
			entry.Values = slices.Clone(entry.Values[:last])
			tail := &entry.Values[last-1]
			tail.Changes = batch.Changes
			tail.Output = batch.Output
			tail.Tail = batch.Tail
			tail.TailOmitted = batch.TailOmitted
			tail.TailClipped = batch.TailClipped
			tail.Exited = batch.Exited
			tail.ExitCode = batch.ExitCode
			tail.Failed = batch.Failed
			tail.Approval = cmp.Or(tail.Approval, batch.Approval)
			tail.Duration = batch.Duration
			tail.Started = batch.Started
			tail.Ended = batch.Ended
		}
		if rec.itemType == "fileChange" && len(entry.Values) == 0 {
			receipt := c.editReceipts[nativeEditItem{rec.threadID, rec.turnID, rec.id}]
			entry.Values = slices.Clone(receipt.edits)
			for i := range entry.Values {
				entry.Values[i].Effect = false
			}
			activity.Identify(entry.Values, rec.seq)
		}
		if len(entry.Values) != 0 && (rec.itemType == "commandExecution" || rec.itemType == "fileChange") {
			key := directApprovalItemKey{threadID, rec.turnID, rec.id}
			approval := c.itemApprovals[key]
			if pendingApprovals[key] {
				approval = "Pending Approval"
			}
			var edits []activity.Value
			if rec.itemType == "commandExecution" {
				edits = c.editReceipts[nativeEditItem{rec.threadID, rec.turnID, rec.id}].edits
			}
			if !batchExit && len(rec.entry.Values) != 0 && (approval != "" || len(edits) > 0) {
				entry.Values = slices.Clone(entry.Values)
			}
			if approval != "" {
				values := entry.Values
				if rec.itemType == "commandExecution" {
					values = values[len(values)-1:]
				}
				for i := range values {
					applyDirectActivityApproval(&values[i], approval)
				}
			}
			if len(edits) != 0 {
				tail := &entry.Values[len(entry.Values)-1]
				// A quiet run with one settled edit can name its result directly.
				// Otherwise the command owns the actor label and its effects nest below it.
				if len(edits) == 1 && edits[0].EditAction != "" &&
					len(entry.Values) == 1 && tail.Verb == "Run" && tail.Exited && !tail.FailedOutcome() &&
					tail.Output == 0 && tail.Approval == "" && len(tail.Changes) == 0 {
					edit := edits[0]
					edit.Source, edit.UserShell, edit.Effect = rec.seq, tail.UserShell, false
					entry.Values[0] = edit
				} else {
					for _, edit := range edits {
						edit.Source = rec.seq
						entry.Values = append(entry.Values, edit)
					}
				}
			}
		}
		entries = append(entries, entry)
		if entry.Seq > lastSeq {
			lastSeq = entry.Seq
		}
	}
	pub := &activity.Publication{
		Entries: entries,
		LastSeq: lastSeq,
		Roster:  c.rosterLocked(),
	}
	if c.review != nil && c.reviewThread == threadID {
		pub.LineCounts, pub.NetCounts = c.review.Counts.Callers, c.review.Counts.Net
	}
	if counts, ok := c.threadNetCounts[threadID]; ok {
		pub.NetCounts = &counts
	}
	return pub
}

func (c *directNativeConnection) rosterLocked() []activity.AgentRow {
	var rows []activity.AgentRow
	if c.family != nil && c.family.Agents != nil && len(c.family.Agents.Roster) > 0 {
		rows = slices.Clone(c.family.Agents.Roster)
	} else if c.mainThread != "" {
		caller := c.threadCallers[c.mainThread]
		if caller == "" {
			caller = "/root"
		}
		rows = []activity.AgentRow{{
			Agent: activity.Agent{
				AgentFacts: activity.AgentFacts{
					Name:   caller,
					Thread: c.mainThread,
				},
			},
		}}
	}
	for i := range rows {
		agent := &rows[i].Agent
		if agent.Thread == c.mainThread && c.activeTurn != "" {
			agent.Responding = true
		}
		for _, rec := range slices.Backward(c.agentWaits[agent.Thread].records) {
			if rec.waitCompleted.IsZero() && rec.entry.Live {
				wait := rec.entry.Values[0]
				agent.Waiting, agent.Wait = true, &wait
				break
			}
		}
		if c.hasPendingRequestForThreadLocked(agent.Thread) {
			agent.Waiting = true
		}
		agent.CurrentAction = c.threadMeta[agent.Thread].activity
		agent.Status = agent.ObservedStatus(agent.LatestKind)
		agent.Skills = c.loadedSkillsLocked(agent.Thread)
		if u, ok := c.threadUsage[agent.Thread]; ok {
			agent.InputTokens = u.InputTokens
			agent.OutputTokens = u.OutputTokens
			agent.TokensKnown = u.TokensKnown
			agent.UsagePartial = u.UsagePartial
			agent.ContextTokens = u.ContextTokens
			agent.ContextWindow = u.ContextWindow
			agent.ContextKnown = u.ContextWindow > 0
			agent.ContextEstimated = u.ContextEstimated
			agent.Cost = u.EstimatedCostUSD
			agent.CostKnown = u.CostKnown
			agent.CostPartial = u.CostPartial
			agent.Roundtrips = u.Roundtrips
			agent.RoundtripsPartial = u.RoundtripsPartial
			agent.Turns = u.Turns
			agent.LastResponse = u.LastResponse
			if u.WorkKnown {
				agent.WorkElapsed = time.Duration(u.WorkDurationMs) * time.Millisecond
				agent.WorkKnown = true
			}
			if agent.Responding {
				agent.WorkSince = u.WorkSince
			}
			if label := u.throughputLabel(); label != "" {
				agent.StatusItems = []presentation.Item{{
					ID:   usagepresentation.Throughput.ID,
					Text: label,
				}}
			}
		}
	}
	// Rank after live status so active work leads its siblings.
	return activity.RankRoster(rows)
}

func parseDirectConfigOverrides(args []string) map[string]any {
	cfg := make(map[string]any)
	for override := range configOverrideValues(args) {
		key, value, ok := strings.Cut(override, "=")
		key = strings.TrimSpace(key)
		if ok && key != "" {
			cfg[key] = parseConfigOverrideValue(value)
		}
	}
	return cfg
}

type directThreadStartResponse struct {
	Thread                  directWireThread         `json:"thread"`
	Model                   string                   `json:"model"`
	ModelProvider           string                   `json:"modelProvider"`
	ReasoningEffort         string                   `json:"reasoningEffort"`
	ServiceTier             string                   `json:"serviceTier"`
	ActivePermissionProfile *directPermissionProfile `json:"activePermissionProfile"`
	RemoteWriteGuard        *bool                    `json:"remoteWriteGuard"`
	ApprovalPolicy          jsontext.Value           `json:"approvalPolicy"`
	ApprovalsReviewer       string                   `json:"approvalsReviewer"`
	Sandbox                 directSandboxPolicy      `json:"sandbox"`
	InstructionSources      []string                 `json:"instructionSources"`
	Cwd                     string                   `json:"cwd"`
}

type directSandboxPolicy struct {
	Type string `json:"type"`
}

func directApprovalLabel(policy jsontext.Value) string {
	var name string
	if json.Unmarshal(policy, &name) == nil {
		return name
	}
	return string(policy)
}

const geminiWebProvider = "gemini-web"

type directWireThread struct {
	Capabilities    map[string]bool `json:"capabilities"`
	ID              string          `json:"id"`
	Name            string          `json:"name"`
	Preview         string          `json:"preview"`
	Cwd             string          `json:"cwd"`
	Model           string          `json:"model"`
	ReasoningEffort string          `json:"reasoningEffort"`
	ServiceTier     string          `json:"serviceTier"`
	UpdatedAt       int64           `json:"updatedAt"`
	GitInfo         struct {
		Branch string `json:"branch"`
	} `json:"gitInfo"`
	ParentThreadID       string           `json:"parentThreadId"`
	CanAcceptDirectInput *bool            `json:"canAcceptDirectInput"`
	Source               jsontext.Value   `json:"source"`
	AgentNickname        string           `json:"agentNickname"`
	AgentRole            string           `json:"agentRole"`
	AgentStatus          jsontext.Value   `json:"agentStatus"`
	ThreadSource         string           `json:"threadSource"`
	Status               jsontext.Value   `json:"status"`
	Turns                []directWireTurn `json:"turns"`
	TokenUsage           *directWireUsage `json:"tokenUsage"`
	Extra                struct {
		Activity string   `json:"activity"`
		Skills   []string `json:"skills"`
	} `json:"extra"`
}

type directWireTurn struct {
	ID         string             `json:"id"`
	Status     string             `json:"status"`
	Items      []jsontext.Value   `json:"items"`
	Error      *binding.TurnError `json:"error"`
	StartedAt  *int64             `json:"startedAt"`
	DurationMS *int64             `json:"durationMs"`
}
