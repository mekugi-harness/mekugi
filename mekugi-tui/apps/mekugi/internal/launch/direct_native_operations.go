package launch

import (
	"cmp"
	"context"
	"crypto/rand"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"math"
	"fmt"
	"net/http"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessioncontrol"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/codexbinding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

func (c *directNativeConnection) Send(ctx context.Context, target sessionapi.NativeTarget, op sessionapi.NativeOperation) (sessionapi.NativeResult, error) {
	var result sessionapi.NativeResult
	var err error
	switch {
	case op.ReviewFile != nil:
		result.ReviewPatch, err = c.readReviewFile(ctx, *op.ReviewFile)
	case op.FollowUp != nil:
		choice := op.FollowUp
		err = c.submitInputTurn(ctx, choice.Thread, codexbinding.Input(composer.Draft{Text: choice.Text}), choice)
	case op.Composer != nil:
		err = c.handleComposer(ctx, target.Thread, *op.Composer)
	case op.Command != nil:
		if *op.Command == "/presets" && op.Editor != nil {
			seed := ""
			if len(op.Editor.Draft.Spans()) == 0 {
				seed = op.Editor.Draft.Text
			}
			err = c.openPresetMenu(ctx, seed)
		} else {
			err = c.handleSlashCommand(ctx, target.Thread, composer.Draft{Text: *op.Command}, sessionpresentation.ComposerIntent{})
		}
	case op.Interrupt != nil:
		err = c.handleInterrupt(ctx, *op.Interrupt)
	case op.Approval != nil:
		err = c.handleApproval(ctx, *op.Approval)
	case op.Answers != nil:
		err = c.handleAnswers(ctx, *op.Answers)
	case op.Display != nil:
		err = c.handleDisplay(ctx, *op.Display)
	case op.Side != nil:
		err = c.handleCloseSide(ctx)
	case op.BTW != nil:
		err = c.handleCloseBTW(ctx, *op.BTW)
	case op.Resume != nil:
		err = c.handleResumeAction(ctx, *op.Resume)
	case op.Output != nil:
		c.handleOutputDemand(*op.Output)
	case op.DetailOutput != nil:
		c.handleDetailOutput(ctx, *op.DetailOutput)
	case op.CloseDetails != nil:
		c.mu.Lock()
		if c.details != nil && c.details.View.ID == *op.CloseDetails {
			c.details = nil
			c.publishLocked()
		}
		c.mu.Unlock()
	case op.Preferences != nil:
		err = c.saveTerminalPreferences(ctx, target, op.Preferences.Presentation)
	case op.Focused != nil:
		c.mu.Lock()
		c.focused = *op.Focused
		c.mu.Unlock()
	case op.Completion != nil:
		c.handleCompletion(ctx, *op.Completion)
	case op.Menu != nil:
		err = c.handleMenu(ctx, *op.Menu, op.Editor)
	case op.Receipt != nil:
		c.handleReceipt(*op.Receipt)
	case op.Details != nil:
		err = c.handleOpenDetails(ctx, *op.Details)
	case op.Panel != nil:
		err = c.handlePanelAction(ctx, *op.Panel)
	case op.StopProcess != nil:
		err = c.handleStopProcess(ctx, *op.StopProcess)
	case op.Reference != nil:
		c.handleReference(*op.Reference)
	case op.Notice != nil:
		c.handleNotice(*op.Notice)
	case op.SaveDraft != nil:
		err = c.saveInputHistory(ctx, target.Thread, *op.SaveDraft)
	}
	c.mu.Lock()
	ver := sessionpresentation.Version{Attachment: c.attachID, Revision: c.revision}
	c.mu.Unlock()
	result.Version = ver
	return result, err
}

func (c *directNativeConnection) handleComposer(ctx context.Context, originMain string, in sessionapi.NativeComposerInput) error {
	text := strings.TrimSpace(in.Draft.Text)
	switch in.Intent.Operation {
	case sessionpresentation.IncreaseEffort:
		return c.stepReasoningEffort(ctx, +1)
	case sessionpresentation.DecreaseEffort:
		return c.stepReasoningEffort(ctx, -1)
	case sessionpresentation.RestoreWaiting:
		return c.editWaiting(ctx, in.Intent.Thread)
	case sessionpresentation.SteerWaiting:
		return c.steerWaiting(ctx, in.Intent.Thread)
	}
	hasAttachments := draftHasAttachments(in.Draft)
	if text == "" && !hasAttachments {
		return nil
	}
	if strings.HasPrefix(text, "/") {
		return c.handleSlashCommand(ctx, originMain, in.Draft, in.Intent)
	}
	c.mu.Lock()
	reviewingHooks := len(c.hookReviews) != 0
	c.mu.Unlock()
	if reviewingHooks {
		return errHookReviewPending
	}
	if strings.HasPrefix(text, "!") {
		if hasAttachments {
			return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: "attachments are not supported with shell commands"}
		}
		cmd := strings.TrimSpace(strings.TrimPrefix(text, "!"))
		if cmd == "" {
			return nil
		}
		c.mu.Lock()
		threadID := c.mainThread
		c.unsubmittedStart = nil
		c.mu.Unlock()
		if threadID == "" {
			return errors.New("no active thread")
		}
		method := "thread/shellCommand"
		if in.Intent.Operation == sessionpresentation.QueueComposer {
			method = "thread/queue/shellCommand"
		}
		err := c.wire.Call(ctx, method, map[string]any{
			"threadId": threadID,
			"command":  cmd,
		}, nil)
		if err == nil {
			c.mu.Lock()
			if c.mainThread == threadID {
				c.resetPredictionLocked("")
				c.publishLocked()
			}
			c.mu.Unlock()
		}
		if refusal, ok := errors.AsType[*nativeAppServerRPCError](err); ok {
			switch refusal.Code {
			case -32600, -32601, -32602:
				return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: refusal.Error()}
			}
		}
		return err
	}

	c.mu.Lock()
	threadID := in.Intent.Thread
	if threadID == "" {
		threadID = c.inputThread
	}
	if threadID == "" {
		threadID = c.mainThread
	}
	turnID := c.activeTurnForLocked(threadID)
	busy := turnID != ""
	main := threadID == c.mainThread
	c.mu.Unlock()
	if threadID == "" {
		return errors.New("no active thread")
	}
	draft := in.Draft.Trimmed()
	if err := draft.ValidateSelections(); err != nil {
		return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: err.Error()}
	}
	input := codexbinding.Input(draft)
	var err error
	switch {
	case in.Intent.Operation == sessionpresentation.QueueComposer && busy:
		err = c.wire.Call(ctx, "thread/queue/add", map[string]any{
			"threadId":            threadID,
			"input":               input,
			"clientUserMessageId": rand.Text(),
		}, nil)
	case busy:
		err = c.steerInput(ctx, directSteerTurnID{thread: threadID, turn: turnID},
			&directSteer{clientID: rand.Text(), draft: draft}, input, nil)
		if refusal, ok := errors.AsType[*nativeAppServerRPCError](err); ok {
			switch refusal.Code {
			case -32600, -32602:
				return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: refusal.Error()}
			}
		}
	default:
		err = c.startInputTurn(ctx, threadID, input)
	}
	if err == nil && main && text != "" {
		// A history failure must never turn an admitted prompt into a retry.
		if saveErr := c.saveInputHistory(ctx, threadID, draft.Text); saveErr != nil {
			c.mu.Lock()
			c.setFeedbackLocked("Could not save terminal input history: "+saveErr.Error(), true)
			c.publishLocked()
			c.mu.Unlock()
		}
	}
	return err
}

// A turn may complete before its turn/start reply reaches the client.
// Keep terminal IDs only for the lifetime of each outstanding start RPC.
type directInputTurnStart struct {
	threadID  string
	completed []string
}

// Display the first input while native turn admission is still in flight.
type directFirstInput struct {
	clientID string
	turnID   string
	entry    activity.Entry
}

func (c *directNativeConnection) startInputTurn(ctx context.Context, threadID string, input []map[string]any) error {
	return c.submitInputTurn(ctx, threadID, input, nil)
}

func (c *directNativeConnection) submitInputTurn(ctx context.Context, threadID string, input []map[string]any, choice *sessionpresentation.FollowUp) error {
	start := &directInputTurnStart{threadID: threadID}
	params := map[string]any{"threadId": threadID, "input": input}
	var clientID string
	c.mu.Lock()
	if len(c.hookReviews) != 0 {
		c.mu.Unlock()
		return errHookReviewPending
	}
	// Check the displayed offer under the same lock that reserves this start.
	// A stale click must never become steering input or a composer command.
	if choice != nil {
		if !slices.Contains(c.availableFollowUpsLocked(threadID), *choice) {
			c.mu.Unlock()
			return sessionpresentation.ErrStaleIntent
		}
		params["expectedPreviousTurnId"] = choice.Turn
	}
	if _, pending := c.firstInputs[threadID]; !pending && len(c.items[threadID]) == 0 {
		content, err := json.Marshal(input)
		if err != nil {
			c.mu.Unlock()
			return err
		}
		message, spans := extractUserMessage(content)
		clientID = rand.Text()
		params["clientUserMessageId"] = clientID
		c.seq++
		c.firstInputs[threadID] = directFirstInput{
			clientID: clientID,
			entry: activity.Entry{
				Facts: activity.Facts{
					Seq: c.seq, Agent: "You", Kind: "user", Text: message, Spans: spans,
					Observed: time.Now(), Unconfirmed: true,
				},
				Revision: 1,
			},
		}
		c.publishLocked()
	}
	// Once dispatched, the first turn may have been admitted even if its
	// reply is lost. A missing rollout is no longer proof of an empty draft.
	if threadID == c.mainThread {
		c.unsubmittedStart = nil
	}
	c.inputTurnStarts = append(c.inputTurnStarts, start)
	if choice != nil {
		c.publishLocked()
	}
	c.mu.Unlock()

	var reply struct {
		Turn struct {
			binding.Turn
			StartedAt *int64 `json:"startedAt"`
		} `json:"turn"`
	}
	err := c.wire.Call(ctx, "turn/start", params, &reply)

	c.mu.Lock()
	defer c.mu.Unlock()
	c.inputTurnStarts = slices.DeleteFunc(c.inputTurnStarts, func(request *directInputTurnStart) bool {
		return request == start
	})
	if choice != nil && slices.Contains(c.threadMeta[threadID].followUps, *choice) {
		if err == nil {
			c.setFollowUpsLocked(threadID, nil)
		}
		c.publishLocked()
	}
	if first, ok := c.firstInputs[threadID]; ok && first.clientID == clientID {
		if err != nil || reply.Turn.ID == "" || slices.Contains(start.completed, reply.Turn.ID) {
			delete(c.firstInputs, threadID)
			c.publishLocked()
		} else {
			first.turnID = reply.Turn.ID
			c.firstInputs[threadID] = first
		}
	}
	if err != nil {
		return err
	}
	if threadID == c.sideThread && c.sideFirstTurn == "" {
		c.sideFirstTurn = reply.Turn.ID
	}
	if threadID != "" && (threadID == c.mainThread || threadID == c.sideThread) &&
		reply.Turn.ID != "" && reply.Turn.Status == "inProgress" &&
		c.activeTurnForLocked(threadID) == "" && !slices.Contains(start.completed, reply.Turn.ID) {
		c.setActiveInputTurnLocked(threadID, reply.Turn.ID, reply.Turn.StartedAt)
		c.publishLocked()
	}
	return nil
}

func draftHasAttachments(draft composer.Draft) bool {
	return len(draft.Images) > 0 || len(draft.AnswerImages) > 0 || draft.AnswerSelections != "" || draft.UserSelections() != ""
}

func (c *directNativeConnection) handleSlashCommand(ctx context.Context, originMain string, draft composer.Draft, intent sessionpresentation.ComposerIntent) error {
	trimmed := draft.Trimmed()
	verb := trimmed.Text
	if sep := strings.IndexFunc(trimmed.Text, unicode.IsSpace); sep >= 0 {
		verb = trimmed.Text[:sep]
	}
	if draftHasAttachments(draft) && verb != "/oneoff" && verb != "/btw" {
		return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: "attachments are not supported with slash commands"}
	}
	restDraft := trimmed
	restDraft.Remove(0, len(verb))
	restDraft = restDraft.Trimmed()
	rest := restDraft.Text
	if verb == "/permission" {
		verb = "/permissions"
	}
	if verb == "/approvals" {
		verb = "/approval"
	}
	c.mu.Lock()
	if !c.supportsCommandLocked(verb) {
		c.mu.Unlock()
		return fmt.Errorf("%s is unavailable for this provider", verb)
	}
	if len(c.hookReviews) != 0 && (verb == "/oneoff" || verb == "/btw" || verb == "/compact") {
		c.mu.Unlock()
		return errHookReviewPending
	}
	mainID, sideID := c.mainThread, c.sideThread
	if ((verb != "/permissions" || rest != "") && c.isPermissionMenuLocked()) ||
		((verb != "/approval" || rest != "") && c.isApprovalMenuLocked()) {
		c.clearMenuLocked()
		c.publishLocked()
	}
	c.mu.Unlock()

	switch verb {
	case "/quit":
		return c.requestQuit(ctx, mainID)
	case "/detach":
		c.finish(&sessionapi.NativeExit{Code: 0})
		return nil
	case "/reload":
		// The terminal reloads a bare /reload itself; only misuse reaches the host.
		if mainID == "" {
			return errors.New("no active thread")
		}
		return errors.New("usage: /reload")
	case "/away":
		if rest != "" {
			return errors.New("usage: /away")
		}
		if mainID == "" {
			return errors.New("no active thread")
		}
		return c.requestAwayMode(ctx, mainID, "toggle")
	case "/compact":
		if rest != "" {
			return errors.New("usage: /compact")
		}
		c.mu.Lock()
		threadID := cmp.Or(intent.Thread, c.inputThread, mainID)
		busy := c.activeTurnForLocked(threadID) != ""
		c.mu.Unlock()
		if threadID == "" {
			return errors.New("no active thread")
		}
		mode := "continueInterrupted"
		if intent.Operation == sessionpresentation.QueueComposer && busy {
			mode = "queue"
		}
		return c.wire.Call(ctx, "thread/compact/start", map[string]string{
			"threadId": threadID, "mode": mode, "contextResetRequestId": rand.Text(),
		}, nil)
	case "/autocompact":
		threadID, _, _ := c.selectedModelSettings()
		if threadID == "" {
			return errors.New("no active thread")
		}
		tokens, err := parseAutoCompactTokens(rest)
		if err != nil {
			return err
		}
		return c.wire.Call(ctx, "thread/settings/update", map[string]any{
			"threadId":           threadID,
			"modelContextWindow": tokens,
		}, nil)
	case "/archive":
		if mainID == "" {
			return errors.New("no active thread")
		}
		c.mu.Lock()
		explanation := "Are you sure? This will archive the current session."
		if c.busy {
			explanation = "This will stop the current turn and archive the session."
		}
		c.openCommandConfirmationLocked(sessionpresentation.MenuArchive, "Archive this session?", explanation, []completion.Choice{
			{ID: 1, Name: "No, don't archive", Description: "Return to the current session"},
			{ID: 2, Name: "Yes, archive", Description: "Archive this session now", Danger: true},
		})
		c.mu.Unlock()
		return nil
	case "/clear":
		return c.clearThread(ctx)
	case "/resume":
		c.mu.Lock()
		active := c.activeTurnForLocked(cmp.Or(intent.Thread, c.inputThread)) != ""
		c.mu.Unlock()
		if active {
			return errors.New("'/resume' is disabled while a task is in progress")
		}
		if rest == "" {
			return c.openResumePicker(ctx)
		}
		return c.resumeByIDOrName(ctx, rest)
	case "/rewind":
		if rest != "" {
			return errors.New("Usage: /rewind")
		}
		return c.openRewind(ctx)
	case "/model":
		if rest != "" {
			return errors.New("Usage: /model")
		}
		threadID, model, _ := c.selectedModelSettings()
		if threadID == "" {
			return errors.New("no active thread")
		}
		return c.openModelMenu(ctx, threadID, model)
	case "/effort", "/reasoning":
		threadID, model, effort := c.selectedModelSettings()
		if threadID == "" {
			return errors.New("no active thread")
		}
		if rest == "" {
			return c.openEffortMenu(ctx, threadID, model, effort)
		}
		return c.wire.Call(ctx, "thread/settings/update", map[string]any{
			"threadId": threadID,
			"effort":   rest,
		}, nil)
	case "/persistent", "/persistence":
		if rest != "" {
			return fmt.Errorf("Usage: %s", verb)
		}
		threadID, model, effort := c.selectedModelSettings()
		if threadID == "" {
			return errors.New("no active thread")
		}
		return c.togglePersistentMode(ctx, threadID, model, effort)
	case "/tier":
		if mainID == "" {
			return errors.New("no active thread")
		}
		if rest == "" {
			return c.openTierMenu(ctx, mainID)
		}
		return c.applyServiceTier(ctx, mainID, rest)
	case "/permissions":
		return c.handlePermissions(ctx, mainID, rest)
	case "/approval":
		return c.handleApprovalMode(ctx, mainID, rest)
	case "/presets":
		return c.openPresetMenu(ctx, "")
	case "/oneoff":
		return c.startSide(ctx, restDraft)
	case "/btw":
		return c.startBTW(ctx, restDraft)
	case "/title":
		if mainID == "" {
			return &sessionapi.NativeFailure{Status: http.StatusBadRequest, Reason: "no active thread"}
		}
		editor := cmp.Or(intent.Thread, mainID)
		if originMain != "" && originMain != mainID || editor != mainID && editor != sideID {
			return &sessionapi.NativeFailure{Status: http.StatusConflict, Reason: "The session changed before the title command ran"}
		}
		if rest == "" {
			return errors.New("Usage: /title TITLE")
		}
		params := struct {
			ThreadID string `json:"threadId"`
			Name     string `json:"name"`
		}{mainID, rest}
		if err := c.wire.Call(ctx, "thread/name/set", params, nil); err != nil {
			return err
		}
		c.mu.Lock()
		defer c.mu.Unlock()
		if c.mainThread == mainID {
			c.title = rest
			c.setFeedbackLocked("Title updated", false)
			c.publishLocked()
		}
		return nil
	case "/status":
		return c.openStatusPanel(ctx)
	case "/context":
		return c.openContextPanel(ctx)
	case "/session":
		return c.openSessionPanel(ctx)
	case "/ps":
		return c.handleOpenDetails(ctx, sessionapi.NativeDetailRequest{Kind: sessionapi.NativeProcessDetails})
	case "/skills":
		c.openSkillsMenu()
		return nil
	case "/fork":
		return c.forkAndSwitchThread(ctx, rest)
	case "/lock":
		if rest != "" {
			return errors.New("Usage: /lock")
		}
		c.mu.Lock()
		c.interruptLocked = true
		c.emitPresentationEffectLocked("Keyboard interrupt locked (/unlock to re-enable)")
		c.mu.Unlock()
		return nil
	case "/unlock":
		if rest != "" {
			return errors.New("Usage: /unlock")
		}
		c.mu.Lock()
		c.interruptLocked = false
		c.emitPresentationEffectLocked("Keyboard interrupt unlocked")
		c.mu.Unlock()
		return nil
	case "/live":
		if rest != "" {
			return errors.New("Usage: /live")
		}
		c.mu.Lock()
		c.liveHidden = !c.liveHidden
		msg := "Live edits shown"
		if c.liveHidden {
			msg = "Live edits hidden"
		}
		c.emitPresentationEffectLocked(msg)
		c.mu.Unlock()
		return nil
	case "/predictions":
		if rest != "" {
			return errors.New("Usage: /predictions")
		}
		c.mu.Lock()
		c.predictionsDisabled = !c.predictionsDisabled
		msg := "Predictions enabled"
		if c.predictionsDisabled {
			c.resetPredictionLocked(c.prediction.turn)
			msg = "Predictions disabled"
		}
		c.emitPresentationEffectLocked(msg)
		c.mu.Unlock()
		return nil
	case "/copy":
		c.openCopyMenu()
		return nil
	default:
		c.mu.Lock()
		c.setFeedbackLocked("Unknown command: "+verb, true)
		c.publishLocked()
		c.mu.Unlock()
		return nil
	}
}

func (c *directNativeConnection) clearThread(ctx context.Context) error {
	params := c.newThreadParams()
	c.mu.Lock()
	if c.mainThread == "" || c.busy || len(c.mainQueue.pending) != 0 {
		c.mu.Unlock()
		return errors.New("wait for the session to be ready and idle before clearing")
	}
	previous := c.mainThread
	params["sessionStartSource"] = "clear"
	params["serviceTier"] = directServiceTierValue(c.tier)
	c.applyCurrentStartSettingsLocked(params)
	c.mu.Unlock()
	if err := c.startFreshThread(ctx, params); err != nil {
		return err
	}
	if err := c.wire.Call(ctx, "thread/unsubscribe", map[string]any{"threadId": previous}, nil); err != nil {
		c.mu.Lock()
		c.setFeedbackLocked("New thread started; could not release the previous thread: "+err.Error(), true)
		c.publishLocked()
		c.mu.Unlock()
	}
	return nil
}

func (c *directNativeConnection) applyCurrentStartSettingsLocked(params map[string]any) {
	params["cwd"] = c.workspace
	if c.model != "" {
		params["model"] = c.model
	}
	if c.modelProvider != "" {
		params["modelProvider"] = c.modelProvider
	}
	config, _ := params["config"].(map[string]any)
	if c.effort != "" {
		if config == nil {
			config = make(map[string]any)
			params["config"] = config
		}
		config["model_reasoning_effort"] = c.effort
	} else {
		delete(config, "model_reasoning_effort")
	}
}

func (c *directNativeConnection) stepReasoningEffort(ctx context.Context, delta int) error {
	threadID, currentModel, currentEffort := c.selectedModelSettings()
	if threadID == "" {
		return nil
	}
	models, err := c.listWireModels(ctx, threadID)
	if err != nil {
		return err
	}
	model, _ := findWireModel(models, currentModel)
	var levels []string
	for _, effort := range model.SupportedReasoningEfforts {
		if effort.ReasoningEffort != "" {
			levels = append(levels, effort.ReasoningEffort)
		}
	}
	if len(levels) == 0 {
		return errors.New("No advertised reasoning effort choices")
	}
	idx := slices.Index(levels, cmp.Or(currentEffort, model.DefaultReasoningEffort))
	if idx < 0 {
		idx = 0
	}
	next := min(max(idx+delta, 0), len(levels)-1)
	return c.wire.Call(ctx, "thread/settings/update", map[string]any{
		"threadId": threadID,
		"effort":   levels[next],
	}, nil)
}

func (c *directNativeConnection) startSide(ctx context.Context, prompt composer.Draft) error {
	prompt = prompt.Trimmed()
	if prompt.Text == "" && !draftHasAttachments(prompt) {
		return errors.New("provide a task for /oneoff")
	}
	c.mu.Lock()
	mainID, quota := c.mainThread, c.rateLimits
	if c.sideThread != "" {
		c.openCommandConfirmationLocked(sessionpresentation.MenuSideReplace, "Replace One-off?",
			"Replace closes only One-off, interrupts its running work and creates a fresh snapshot of Main.", []completion.Choice{
				{ID: 1, Name: "Cancel"},
				{ID: 2, Name: "Replace", Danger: true},
			})
		c.sideReplaceTask = prompt.Clone()
		c.mu.Unlock()
		return nil
	}
	c.mu.Unlock()
	if mainID == "" {
		return errors.New("no active thread")
	}
	var resp directThreadStartResponse
	params := map[string]any{
		"threadId":     mainID,
		"threadSource": "mekugi_side",
		"excludeTurns": true,
	}
	if err := c.wire.Call(ctx, "thread/fork", params, &resp); err != nil {
		return fmt.Errorf("fork side thread: %w", err)
	}
	sideID := resp.Thread.ID
	if resp.ReasoningEffort == persistentReasoningEffort {
		if models, err := c.listWireModels(ctx, sideID); err == nil {
			if m, ok := findWireModel(models, resp.Model); ok {
				if fallback := nonPersistentSideChatEffort(m); fallback != "" {
					if err := c.wire.Call(ctx, "thread/settings/update", map[string]any{
						"threadId": sideID,
						"effort":   fallback,
					}, nil); err == nil {
						resp.ReasoningEffort = fallback
					}
				}
			}
		}
	}
	c.mu.Lock()
	c.sideThread = sideID
	c.observeThreadMetaLocked(sideID, resp.Thread, resp.Model, resp.ReasoningEffort, resp.ServiceTier, cmp.Or(resp.Cwd, resp.Thread.Cwd, c.workspace), true)
	// The fork shares Main's account quota even if Main later resumes another family.
	c.sideRateLimits = quota
	c.sideFirstTurn = ""
	c.sideModel, c.sideEffort = resp.Model, resp.ReasoningEffort
	c.rememberEffortBeforePersistentLocked(sideID, resp.ReasoningEffort)
	c.inputThread = sideID
	c.displayedThread = sideID
	c.threadCallers[sideID] = sessionpresentation.SideCaller
	c.applyThreadUsageLocked(sideID, resp.Thread.TokenUsage)
	c.observeThreadSkillsLocked(sideID, resp.Thread.Extra.Skills)
	c.publishLocked()
	c.mu.Unlock()
	input := codexbinding.Input(prompt)
	return c.startInputTurn(ctx, sideID, input)
}

func (c *directNativeConnection) handleCloseSide(ctx context.Context) error {
	c.mu.Lock()
	sideID := c.sideThread
	c.mu.Unlock()
	if sideID == "" {
		return nil
	}
	if err := c.wire.Call(ctx, "thread/delete", map[string]any{"threadId": sideID}, nil); err != nil {
		return err
	}
	c.mu.Lock()
	delete(c.firstInputs, sideID)
	delete(c.threadMeta, sideID)
	c.sideThread = ""
	c.sideRateLimits = nil
	c.sideFirstTurn = ""
	c.sideModel, c.sideEffort = "", ""
	delete(c.effortBeforePersistent, sideID)
	delete(c.cachedModelsByThread, sideID)
	c.sideActiveTurn = ""
	c.sideTurnStatus = sessionpresentation.Label{}
	c.sideQueue = directQueueState{}
	if c.settingsMenuThread == sideID || c.menu != nil && c.menu.Kind == sessionpresentation.MenuSideReplace {
		c.clearMenuLocked()
	}
	c.busy = c.activeTurn != ""
	c.inputThread = c.mainThread
	c.displayedThread = c.mainThread
	c.publishLocked()
	c.mu.Unlock()
	return nil
}

func (c *directNativeConnection) startBTW(ctx context.Context, prompt composer.Draft) error {
	prompt = prompt.Trimmed()
	if prompt.Text == "" && !draftHasAttachments(prompt) {
		return errors.New("provide a question for /btw")
	}
	c.mu.Lock()
	mainID := c.mainThread
	btwID := c.btwThread
	btwMain := c.btwMainThread
	btwRunning := c.btwRunning
	btwStatus := c.btw.Status
	c.mu.Unlock()
	if mainID == "" {
		return errors.New("no active thread")
	}
	if btwID != "" && btwMain != mainID {
		if err := c.deleteBTW(ctx, btwID); err != nil {
			return err
		}
		btwID = ""
		btwRunning = false
		btwStatus = ""
	}
	if btwRunning {
		return &sessionapi.NativeFailure{Status: http.StatusConflict, Reason: "wait for the current /btw answer to finish"}
	}
	if btwStatus == conversation.SideCompactionRequired {
		return errors.New(btwStatus)
	}
	if btwID == "" {
		var resp directThreadStartResponse
		if err := c.wire.Call(ctx, "thread/fork", map[string]any{
			"threadId":       mainID,
			"threadSource":   "mekugi_btw",
			"excludeTurns":   true,
			"sandbox":        "read-only",
			"approvalPolicy": "never",
		}, &resp); err != nil {
			return fmt.Errorf("fork side answer: %w", err)
		}
		btwID = resp.Thread.ID
	}
	question := prompt.Text
	if question == "" {
		question = "(attachment)"
	}
	c.mu.Lock()
	c.btwThread = btwID
	c.btwMainThread = mainID
	c.btw.Begin(question)
	exchange := c.btw.ID
	c.btwRunning = true
	c.publishLocked()
	c.mu.Unlock()
	err := c.wire.Call(ctx, "turn/start", map[string]any{
		"threadId":     btwID,
		"input":        codexbinding.Input(prompt),
		"environments": []any{},
	}, nil)
	if err != nil {
		c.mu.Lock()
		if c.btwThread == btwID && c.btw.ID == exchange {
			c.btwRunning = false
			c.btw.Status, c.btw.Alert = err.Error(), true
			c.publishLocked()
		}
		c.mu.Unlock()
	}
	return err
}

func (c *directNativeConnection) handleCloseBTW(ctx context.Context, intent sessionpresentation.CloseSideIntent) error {
	c.mu.Lock()
	btwID := c.btwThread
	current := btwID != "" && intent.Key == btwID && intent.Exchange == c.btw.ID
	c.mu.Unlock()
	if !current {
		return sessionpresentation.ErrStaleIntent
	}
	return c.deleteBTW(ctx, btwID)
}

func (c *directNativeConnection) deleteBTW(ctx context.Context, btwID string) error {
	if err := c.wire.Call(ctx, "thread/delete", map[string]any{"threadId": btwID}, nil); err != nil {
		return err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.btwThread != btwID {
		return nil
	}
	c.btwThread = ""
	c.btwMainThread = ""
	c.btw = conversation.SideAnswer{}
	c.btwTail = nil
	c.btwCompletedAnswer = ""
	c.btwRunning = false
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) handleInterrupt(ctx context.Context, intent sessionpresentation.InterruptIntent) error {
	c.mu.Lock()
	threadID := intent.Target.Thread
	if threadID == "" {
		threadID = c.inputThread
	}
	if threadID == "" {
		threadID = c.mainThread
	}
	activeTurn := c.activeTurnForLocked(threadID)
	turnID := cmp.Or(intent.Target.Turn, activeTurn)
	key := directSteerTurnID{thread: threadID, turn: turnID}
	var steers *directSteerTurn
	if intent.Mode == sessioncontrol.RestoreWaiting && turnID != "" && turnID == activeTurn &&
		c.queueForThreadLocked(threadID) != nil {
		steers = c.steerTurnLocked(key)
	}
	c.mu.Unlock()
	if threadID == "" {
		return nil
	}
	params := map[string]any{"threadId": threadID}
	if turnID != "" {
		params["turnId"] = turnID
	}
	if steers == nil {
		return c.wire.Call(ctx, "turn/interrupt", params, nil)
	}
	return c.interruptAndRestore(ctx, key, steers, params)
}

func (c *directNativeConnection) handleApproval(ctx context.Context, intent sessionpresentation.ApprovalIntent) error {
	c.mu.Lock()
	if len(c.hookReviews) > 0 && c.hookReviews[0].view.ID == intent.Request {
		return c.decideHookReview(ctx, intent, &c.hookReviews[0])
	}
	req := c.requests[intent.Request]
	if req == nil || req.approval == nil {
		c.mu.Unlock()
		return sessionpresentation.ErrStaleIntent
	}
	decision := "decline"
	if intent.Choice >= 0 && intent.Choice < len(req.approval.Choices) {
		choice := req.approval.Choices[intent.Choice]
		switch {
		case choice.Approve && choice.Session:
			decision = "acceptForSession"
		case choice.Approve:
			decision = "accept"
		case choice.Deny:
			decision = "decline"
		}
	}
	delete(c.requests, intent.Request)
	c.touchApprovalItemLocked(req.approvalItemKey())
	c.requestOrder = slices.DeleteFunc(c.requestOrder, func(id string) bool { return id == intent.Request })
	c.releaseIdleChildSubscriptionLocked(req.threadID)
	c.publishLocked()
	c.mu.Unlock()

	if req.method == "item/permissions/requestApproval" {
		var payload struct {
			Permissions jsontext.Value `json:"permissions"`
		}
		_ = json.Unmarshal(req.rawParams, &payload)
		scope := "turn"
		if decision == "acceptForSession" {
			scope = "session"
		}
		if decision == "decline" || len(payload.Permissions) == 0 {
			return c.wire.Respond(ctx, req.id, map[string]any{
				"permissions": map[string]any{},
				"scope":       "turn",
			})
		}
		return c.wire.Respond(ctx, req.id, map[string]any{
			"permissions": payload.Permissions,
			"scope":       scope,
		})
	}
	if req.shellGuard {
		result := map[string]any{"decision": decision}
		if intent.Reason != "" {
			result["reason"] = intent.Reason
		}
		return c.wire.Respond(ctx, req.id, result)
	}
	result := map[string]any{"decision": decision}
	if intent.Reason != "" {
		result["reason"] = intent.Reason
	}
	return c.wire.Respond(ctx, req.id, result)
}

func (c *directNativeConnection) handleAnswers(ctx context.Context, in sessionapi.NativeAnswers) error {
	c.mu.Lock()
	req := c.requests[in.Call]
	if req == nil || !c.questionAvailableLocked(req) {
		c.mu.Unlock()
		return sessionpresentation.ErrStaleIntent
	}
	if !req.question.Sync {
		return c.answerAsyncQuestions(ctx, in, req)
	}
	var answers []binding.QuestionAnswer
	if !req.secret {
		for _, ans := range in.Answers {
			i := slices.IndexFunc(req.question.Questions, func(q prompt.QuestionView) bool { return q.ID == ans.Question })
			if i < 0 || ans.Choice < 0 || ans.Choice > len(req.question.Questions[i].Choices) {
				c.mu.Unlock()
				return prompt.ErrQuestionUnavailable
			}
			reply := binding.QuestionAnswer{ID: ans.Question}
			switch {
			case ans.Skip:
				reply.Skipped = true
			case ans.Choice == len(req.question.Questions[i].Choices):
				reply.Other = cmp.Or(ans.Secret, ans.Draft.Text)
			default:
				reply.Choice = ans.Choice + 1
				reply.Note = ans.Note
			}
			answers = append(answers, reply)
		}
	}
	delete(c.requests, in.Call)
	c.requestOrder = slices.DeleteFunc(c.requestOrder, func(id string) bool { return id == in.Call })
	c.releaseIdleChildSubscriptionLocked(req.threadID)
	c.publishLocked()
	c.mu.Unlock()

	if req.secret {
		secret := ""
		declined := in.Incomplete || len(in.Answers) == 0
		if len(in.Answers) > 0 {
			if in.Answers[0].Skip {
				declined = true
			}
			secret = in.Answers[0].Secret
			if secret == "" {
				secret = in.Answers[0].Draft.Text
			}
		}
		if declined || secret == "" {
			return c.wire.Respond(ctx, req.id, map[string]any{"decision": "decline"})
		}
		return c.wire.Respond(ctx, req.id, map[string]any{"decision": "provide", "secret": secret})
	}
	return c.wire.Respond(ctx, req.id, binding.EncodeQuestionResponse(answers))
}

func (c *directNativeConnection) handleDisplay(ctx context.Context, intent sessionpresentation.DisplayIntent) error {
	if intent.Thread.ID == "" {
		return nil
	}
	c.mu.Lock()
	c.displayGen++
	c.displayedThread = intent.Thread.ID
	if intent.Thread.Caller != "" {
		c.threadCallers[intent.Thread.ID] = intent.Thread.Caller
	}
	if intent.Thread.ID == c.mainThread || intent.Thread.ID == c.sideThread {
		c.inputThread = intent.Thread.ID
	}
	c.publishLocked()
	c.signalDisplayLocked()
	c.mu.Unlock()
	return nil
}

func (c *directNativeConnection) displayLoop() {
	for {
		select {
		case <-c.ctx.Done():
			return
		case <-c.displayPending:
			c.syncDisplayedThread()
		}
	}
}

func (c *directNativeConnection) syncDisplayedThread() {
	c.mu.Lock()
	target := c.displayedThread
	gen := c.displayGen
	mainID := c.mainThread
	sideID := c.sideThread
	isChild := target != "" && target != mainID && target != sideID
	alreadySubscribed := isChild && c.subscribedChildren[target]
	childLoaded := isChild && c.threadMeta[target].loaded
	activeInput := !isChild && target != "" && c.activeTurnForLocked(target) != ""
	var unsubscribe []string
	for id := range c.subscribedChildren {
		if id == mainID || id == sideID || (id != target && !c.hasPendingRequestForThreadLocked(id)) {
			unsubscribe = append(unsubscribe, id)
		}
	}
	c.mu.Unlock()

	for _, id := range unsubscribe {
		_ = c.wire.Call(c.ctx, "thread/unsubscribe", map[string]any{"threadId": id}, nil)
		c.mu.Lock()
		delete(c.subscribedChildren, id)
		c.mu.Unlock()
	}
	if target == "" {
		return
	}
	c.mu.Lock()
	stale := c.displayGen != gen || c.displayedThread != target
	c.mu.Unlock()
	if stale {
		return
	}
	switch {
	case isChild && childLoaded && !alreadySubscribed:
		if err := c.subscribeChildThread(c.ctx, target, map[string]any{"threadId": target}); err != nil {
			c.mu.Lock()
			meta := c.threadMeta[target]
			meta.loaded = false
			c.threadMeta[target] = meta
			c.mu.Unlock()
			c.reloadThreadTranscriptIfCurrent(c.ctx, target, gen)
		}
	case isChild && alreadySubscribed:
		// Already subscribed and receiving live notifications on c.wire.
	case !activeInput:
		c.reloadThreadTranscriptIfCurrent(c.ctx, target, gen)
	}
	c.requestChanges(target)
	c.requestRosterCounts()
}

func (c *directNativeConnection) releaseIdleChildSubscriptionLocked(threadID string) {
	if threadID != "" && threadID != c.displayedThread && c.subscribedChildren[threadID] && !c.hasPendingRequestForThreadLocked(threadID) {
		c.signalDisplayLocked()
	}
}

func (c *directNativeConnection) subscribeChildThread(ctx context.Context, threadID string, params map[string]any) error {
	c.mu.Lock()
	before := c.threadMeta[threadID].childTurn
	c.mu.Unlock()
	var resp directThreadStartResponse
	if err := c.wire.Call(ctx, "thread/resume", params, &resp); err != nil {
		return err
	}
	c.mu.Lock()
	if c.subscribedChildren == nil {
		c.subscribedChildren = make(map[string]bool)
	}
	isStillChild := threadID != c.mainThread && threadID != c.sideThread
	if isStillChild {
		c.subscribedChildren[threadID] = true
	}
	c.observeThreadMetaLocked(threadID, resp.Thread, resp.Model, resp.ReasoningEffort, resp.ServiceTier, resp.Cwd, true)
	c.applyThreadUsageLocked(threadID, resp.Thread.TokenUsage)
	c.observeThreadSkillsLocked(threadID, resp.Thread.Extra.Skills)
	if c.displayedThread == threadID {
		c.hydrateThreadTurnsLocked(threadID, resp.Thread.Turns)
		if isStillChild {
			c.restoreChildTurnLocked(threadID, resp.Thread, before)
		}
		c.publishLocked()
	} else if isStillChild {
		c.signalDisplayLocked()
	}
	c.mu.Unlock()
	return nil
}

const resumeHyphenatedUUID = `[[:xdigit:]]{8}(?:-[[:xdigit:]]{4}){3}-[[:xdigit:]]{12}`

var resumeUUID = regexp.MustCompile(`^(?:[[:xdigit:]]{32}|` + resumeHyphenatedUUID +
	`|\{` + resumeHyphenatedUUID + `\}|urn:uuid:` + resumeHyphenatedUUID + `)$`)

func (c *directNativeConnection) resumeByIDOrName(ctx context.Context, target string) error {
	c.mu.Lock()
	current := c.mainThread
	c.mu.Unlock()
	if resumeUUID.MatchString(target) {
		id := strings.Trim(strings.TrimPrefix(target, "urn:uuid:"), "{}")
		if strings.EqualFold(strings.ReplaceAll(id, "-", ""), strings.ReplaceAll(current, "-", "")) {
			return nil
		}
		return c.resumeThread(ctx, target)
	}

	// Native list search narrows candidates; only an exact, unique display label
	// is accepted, as in the stock terminal's named-session lookup.
	params := map[string]any{
		"limit": 100, "modelProviders": []string{}, "archived": false,
		"useStateDbOnly": true, "sortKey": "created_at", "searchTerm": target,
	}
	var match string
	for {
		var page directResumePage
		if err := c.wire.Call(ctx, "thread/list", params, &page); err != nil {
			return fmt.Errorf("find saved session: %w", err)
		}
		for _, th := range page.Data {
			if th.ID == "" || th.ThreadSource == "mekugi_side" || resumeThreadLabel(th) != target {
				continue
			}
			if match != "" && match != th.ID {
				return fmt.Errorf("multiple sessions match %q; use a session UUID to disambiguate", target)
			}
			match = th.ID
		}
		if page.NextCursor == "" {
			break
		}
		params["cursor"] = page.NextCursor
	}
	if match == "" {
		return fmt.Errorf("no saved chat found matching %q", target)
	}
	if match == current {
		return nil
	}
	return c.resumeThread(ctx, match)
}

func (c *directNativeConnection) handleResumeAction(ctx context.Context, action sessionpresentation.ResumeAction) error {
	c.mu.Lock()
	view := c.resumeView
	if view == nil || action.Picker != view.ID {
		c.mu.Unlock()
		return nil
	}
	active := c.activeTurnForLocked(c.inputThread) != ""
	current := c.mainThread
	c.mu.Unlock()

	next := *view
	switch action.Kind {
	case sessionpresentation.ResumeChoose:
		if !slices.ContainsFunc(view.Rows, func(row sessionpresentation.ResumeRow) bool { return row.ID == action.Thread }) {
			return nil
		}
		if active {
			return c.reportResumeError(view, errors.New("'/resume' is disabled while a task is in progress"), false)
		}
		if view.Archived {
			if err := c.wire.Call(ctx, "thread/unarchive", map[string]string{"threadId": action.Thread}, nil); err != nil {
				return c.reportResumeError(view, fmt.Errorf("restore archived session: %w", err), false)
			}
			// Restoration succeeded even if attaching to the session fails.
			next.Rows = slices.DeleteFunc(slices.Clone(view.Rows), func(row sessionpresentation.ResumeRow) bool {
				return row.ID == action.Thread
			})
			c.mu.Lock()
			if c.resumeView != view {
				c.mu.Unlock()
				return nil
			}
			c.resumeView = &next
			c.publishLocked()
			c.mu.Unlock()
			view = &next
		}
		if action.Thread != current {
			if err := c.resumeThread(ctx, action.Thread); err != nil {
				return c.reportResumeError(view, err, false)
			}
			return nil
		}
	case sessionpresentation.ResumePage:
		if action.After == "" || action.After != view.PageAfter {
			return nil
		}
		return c.loadResumeList(ctx, view, next)
	case sessionpresentation.ResumeToggleWorkspace, sessionpresentation.ResumeToggleArchived:
		if action.Kind == sessionpresentation.ResumeToggleArchived {
			next.Archived = !view.Archived
		} else {
			next.All = !view.All
		}
		next.Rows, next.PageAfter = nil, ""
		return c.loadResumeList(ctx, view, next)
	case sessionpresentation.ResumeDismiss:
		if view.Startup {
			if err := c.startFreshThread(ctx, c.newThreadParams()); err != nil {
				return c.reportResumeError(view, err, false)
			}
			return nil
		}
	case sessionpresentation.ResumeCancel:
		if view.Startup {
			c.finish(&sessionapi.NativeExit{Code: 0})
		}
	default:
		return nil
	}
	c.mu.Lock()
	if c.resumeView == view {
		c.resumeView = nil
		c.publishLocked()
	}
	c.mu.Unlock()
	return nil
}

func (c *directNativeConnection) handleOutputDemand(demand sessionapi.NativeOutputDemand) {
	c.mu.Lock()
	defer c.mu.Unlock()
	results := make([]activity.OutputResult, 0, len(demand.Demands))
	threadID := c.mainThread
	if demand.Agent && c.displayedThread != "" {
		threadID = c.displayedThread
	}
	for _, d := range demand.Demands {
		rec := c.findRecordBySeqLocked(threadID, d.Source)
		if rec == nil {
			continue
		}
		view := activityfeed.OutputView{Lines: directOutputLines(rec.output), Done: rec.entry.OutputComplete}
		if rec.itemType == "commandExecution" && len(rec.entry.Values) != 0 {
			value := rec.entry.Values[len(rec.entry.Values)-1]
			view.Exited, view.Exit = value.Exited, value.ExitCode
		}
		results = append(results, activity.OutputResult{Demand: d, View: view})
	}
	if demand.Agent {
		c.agentOutput = results
	} else {
		c.mainOutput = results
	}
	c.publishLocked()
}

func parseAutoCompactTokens(raw string) (*int64, error) {
	const usage = "Usage: /autocompact <tokens|default> (e.g. 200k, 500000, 1m)"
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return nil, errors.New(usage)
	}
	lower := strings.ToLower(trimmed)
	if lower == "default" || lower == "reset" {
		return nil, nil
	}
	var scale int64 = 1
	switch {
	case strings.HasSuffix(lower, "k"):
		scale = 1_000
		lower = lower[:len(lower)-1]
	case strings.HasSuffix(lower, "m"):
		scale = 1_000_000
		lower = lower[:len(lower)-1]
	}
	cleaned := strings.NewReplacer(",", "", "_", "").Replace(lower)
	if cleaned == "" {
		return nil, errors.New(usage)
	}
	wholePart, fracPart, hasDot := strings.Cut(cleaned, ".")
	if hasDot && strings.Contains(fracPart, ".") {
		return nil, errors.New(usage)
	}
	if wholePart == "" && fracPart == "" {
		return nil, errors.New(usage)
	}
	var whole int64
	if wholePart != "" {
		parsed, err := strconv.ParseInt(wholePart, 10, 64)
		if err != nil || parsed < 0 {
			return nil, errors.New(usage)
		}
		whole = parsed
	}
	if whole > math.MaxInt64/scale {
		return nil, errors.New(usage)
	}
	total := whole * scale
	if hasDot {
		if fracPart == "" {
			return nil, errors.New(usage)
		}
		fracScale := scale
		for i := range len(fracPart) {
			ch := fracPart[i]
			if ch < '0' || ch > '9' {
				return nil, errors.New(usage)
			}
			if fracScale%10 != 0 {
				return nil, errors.New(usage)
			}
			fracScale /= 10
			add := int64(ch-'0') * fracScale
			if total > math.MaxInt64-add {
				return nil, errors.New(usage)
			}
			total += add
		}
	}
	if total <= 0 {
		return nil, errors.New(usage)
	}
	return &total, nil
}
