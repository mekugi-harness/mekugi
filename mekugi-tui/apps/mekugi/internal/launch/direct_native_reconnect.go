package launch

import (
	"context"
	"encoding/json/jsontext"
	"errors"
	"fmt"
	"maps"
	"os"
	"slices"
	"syscall"
	"time"

	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
)

type directReconnectState struct {
	reloadWorkspace                                        string
	unsubmittedStart                                       map[string]any
	draftPermissions                                       directDraftPermissions
	liveChildren                                           map[string]string
	main, parent, side, sideFirstTurn, btw, btwMain, input string
	displayed                                              sessionpresentation.Thread
	answer                                                 conversation.SideAnswer
	completedAnswer                                        string
}

// replacedDraftThread identifies an unsaved Main replaced at bootstrap.
func (c *directNativeConnection) replacedDraftThread() string { return c.replacedUnsubmitted }

func (c *directNativeConnection) Reconnect(ctx context.Context) (nativeSessionConnection, error) {
	c.mu.Lock()
	state := directReconnectState{
		unsubmittedStart: c.unsubmittedStart,
		draftPermissions: c.draftPermissions,
		main:             c.mainThread,
		parent:           c.ownerThread,
		input:            c.inputThread,
		displayed:        sessionpresentation.Thread{ID: c.displayedThread, Caller: c.threadCallers[c.displayedThread]},
		side:             c.sideThread,
		sideFirstTurn:    c.sideFirstTurn,
		btw:              c.btwThread,
		btwMain:          c.btwMainThread,
		answer:           c.btw,
		completedAnswer:  c.btwCompletedAnswer,
	}
	for id, meta := range c.threadMeta {
		if id != state.main && id != state.side && (c.subscribedChildren[id] || (id == state.displayed.ID && meta.loaded)) {
			if state.liveChildren == nil {
				state.liveChildren = make(map[string]string)
			}
			state.liveChildren[id] = meta.parent
		}
	}
	c.mu.Unlock()

	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	var err error
	for attempt := range 4 {
		if attempt > 0 {
			select {
			case <-ctx.Done():
				return nil, ctx.Err()
			case <-time.After(100 * time.Millisecond << (attempt - 1)):
			}
		}
		err = ensureNativeServerForReconnect(ctx, c.opts.socket)
		if err == nil {
			var next *directNativeConnection
			next, err = newDirectNativeConnection(ctx, c.opts, &state)
			if err == nil {
				return next, nil
			}
		}
		if !controlapi.NativeServerDisconnected(err) && !errors.Is(err, os.ErrNotExist) && !errors.Is(err, syscall.ECONNREFUSED) {
			break
		}
	}
	return nil, fmt.Errorf("reconnect to native server: %w", err)
}

func (c *directNativeConnection) rememberUnsubmittedSettingsLocked(policy jsontext.Value, reviewer string) {
	if c.unsubmittedStart == nil {
		return
	}
	// A fresh Main has no rollout. Keep the start template on the
	// last confirmed settings, never on a pending update request.
	params := maps.Clone(c.unsubmittedStart)
	config, _ := params["config"].(map[string]any)
	if config != nil {
		config = maps.Clone(config)
		params["config"] = config
		delete(config, "model")
		delete(config, "model_provider")
		delete(config, "service_tier")
	}
	c.applyCurrentStartSettingsLocked(params)
	params["cwd"] = c.draftPermissions.initial.cwd
	// Native start maps explicit null to the "default" choice. Omit an
	// unset tier, and retain any concrete choice exactly as confirmed.
	if c.tier == "" {
		delete(params, "serviceTier")
	} else {
		params["serviceTier"] = c.tier
	}
	if len(policy) != 0 {
		delete(config, "approval_policy")
		params["approvalPolicy"] = policy
	}
	if reviewer != "" {
		delete(config, "approvals_reviewer")
		params["approvalsReviewer"] = reviewer
	}
	c.draftPermissions.remember(directDraftPermissionScope{c.workspace, c.permissionProfile})
	c.unsubmittedStart = params
}

// A fresh Main has no rollout until its first input. Only replace that
// launch when the native resume response confirms the exact missing ID.
func (c *directNativeConnection) recoverUnstartedThread(ctx context.Context, attachThread string, resumeErr error, state directReconnectState) error {
	refusal, ok := errors.AsType[*nativeAppServerRPCError](resumeErr)
	if !ok || refusal.Code != -32600 || refusal.Message != "no rollout found for thread id "+attachThread ||
		state.unsubmittedStart == nil || attachThread != state.main ||
		state.side != "" || state.btw != "" || state.displayed.ID != state.main || state.input != state.main {
		return resumeErr
	}
	if err := c.startFreshThread(ctx, state.unsubmittedStart); err != nil {
		return resumeErr
	}
	if err := c.restoreUnsubmittedPermissions(ctx, state); err != nil {
		return err
	}
	c.replacedUnsubmitted = state.main
	return nil
}

// Native responses and notifications share a reader. Drain it while
// reattaching, but project notifications only after all thread snapshots
// are installed so a later snapshot cannot overwrite a live change.
func (c *directNativeConnection) recoverAttachment(ctx context.Context, state directReconnectState) ([]appserver.Message, error) {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	done := make(chan error, 1)
	go func() {
		err := c.recoverThreads(ctx, state)
		if err == nil && c.mainThread == state.main {
			switch state.reloadWorkspace {
			case "":
				err = c.restoreAttachment(ctx, state)
			case c.workspace:
				// A lost One-off must not prevent Main from opening. The
				// terminal reports an absent slot and prints its draft.
				_ = c.restoreAttachment(ctx, state)
			}
		}
		done <- err
	}()
	var pending []appserver.Message
	events := c.wire.Events()
	remaining := 64 << 20 // One maximum native wire message, including per-entry storage.
	for {
		select {
		case err := <-done:
			return pending, err
		case msg, ok := <-events:
			if !ok {
				events = nil
				continue
			}
			remaining -= 256 + len(msg.Method) + len(msg.ID) + len(msg.Params) + len(msg.Result)
			if msg.Error != nil {
				remaining -= len(msg.Error.Message) + len(msg.Error.Data)
			}
			if remaining < 0 {
				cancel()
				<-done
				return nil, errors.New("too much native traffic during reconnect")
			}
			pending = append(pending, msg)
		}
	}
}

func (c *directNativeConnection) recoverThreads(ctx context.Context, state directReconnectState) error {
	if state.main == "" || state.reloadWorkspace != "" {
		// A reload is a fresh launch with the original invocation overrides.
		return c.bootstrap(ctx)
	}
	err := c.resumeWithOwners(ctx, state.main, state.parent, c.attachResumedThread)
	if err != nil {
		return c.recoverUnstartedThread(ctx, state.main, err, state)
	}
	return nil
}

// Cold V2 agents need a loaded immediate parent. Temporary ancestors need
// neither a transcript nor a subscription once the target has resumed.
func (c *directNativeConnection) resumeWithOwners(ctx context.Context, target, parent string, resume func(context.Context, string, map[string]any) error) error {
	var missing []string
	for parent != "" && parent != c.mainThread {
		if parent == target || slices.Contains(missing, parent) {
			return fmt.Errorf("invalid parent chain for thread %s", target)
		}
		var read struct {
			Thread struct {
				Parent string `json:"parentThreadId"`
				Status struct {
					Type string `json:"type"`
				} `json:"status"`
			} `json:"thread"`
		}
		if err := c.wire.Call(ctx, "thread/read", map[string]string{"threadId": parent}, &read); err != nil {
			return fmt.Errorf("read parent thread %s: %w", parent, err)
		}
		if read.Thread.Status.Type != "notLoaded" {
			break
		}
		missing = append(missing, parent)
		parent = read.Thread.Parent
	}
	for _, parent := range slices.Backward(missing) {
		params := c.resumeParams(parent)
		params["excludeTurns"] = true
		if err := c.wire.Call(ctx, "thread/resume", params, nil); err != nil {
			return fmt.Errorf("resume parent thread %s: %w", parent, err)
		}
	}
	if err := resume(ctx, target, c.resumeParams(target)); err != nil {
		return err
	}
	for _, parent := range missing {
		if err := c.wire.Call(ctx, "thread/unsubscribe", map[string]string{"threadId": parent}, nil); err != nil {
			return fmt.Errorf("release parent thread %s: %w", parent, err)
		}
	}
	return nil
}

// Restore additional subscriptions before the replacement event loop processes
// new notifications. Never recreate forks or submit their turns again.
func (c *directNativeConnection) restoreAttachment(ctx context.Context, state directReconnectState) error {
	for _, id := range []string{state.side, state.btw} {
		if id == "" {
			continue
		}
		var resp directThreadStartResponse
		if err := c.wire.Call(ctx, "thread/resume", c.resumeParams(id), &resp); err != nil {
			return fmt.Errorf("resume native thread %s: %w", id, err)
		}
		if resp.Thread.ID != id || (id == state.side && resp.Thread.ThreadSource != "" && resp.Thread.ThreadSource != "mekugi_side") {
			return fmt.Errorf("unexpected native thread while resuming %s", id)
		}
		c.mu.Lock()
		turns := resp.Thread.Turns
		if id == state.side {
			c.sideThread, c.sideModel, c.sideEffort = id, resp.Model, resp.ReasoningEffort
			c.observeThreadMetaLocked(id, resp.Thread, resp.Model, resp.ReasoningEffort, resp.ServiceTier, resp.Cwd, true)
			c.rememberEffortBeforePersistentLocked(id, resp.ReasoningEffort)
			c.threadCallers[id] = sessionpresentation.SideCaller
			c.sideFirstTurn = state.sideFirstTurn
			// Main may have switched families since the fork. Start empty
			// and accept quota updates scoped to the resumed One-off.
			c.sideRateLimits = new([2]*sessionpresentation.CaptionLimit)
			// A fork includes Main's earlier turns. Only a confirmed
			// boundary can expose its own transcript.
			first := slices.IndexFunc(turns, func(t directWireTurn) bool { return t.ID == state.sideFirstTurn })
			if state.sideFirstTurn == "" || first < 0 {
				turns = nil
			} else {
				turns = turns[first:]
			}
			if len(turns) != 0 {
				last := turns[len(turns)-1]
				if last.Status == "inProgress" {
					c.setActiveInputTurnLocked(id, last.ID, last.StartedAt)
				} else {
					c.sideTurnStatus = directFinishedTurnStatus(last.Status, last.DurationMS)
				}
			}
			c.applyThreadUsageLocked(id, resp.Thread.TokenUsage)
			c.observeThreadSkillsLocked(id, resp.Thread.Extra.Skills)
			c.hydrateThreadTurnsLocked(id, turns)
		} else {
			c.btwThread, c.btwMainThread, c.btw, c.btwCompletedAnswer = id, state.btwMain, state.answer, state.completedAnswer
			if len(turns) != 0 {
				last := turns[len(turns)-1]
				c.btw.Answer = nil
				for _, item := range last.Items {
					c.projectWireItemLocked(id, last.ID, item, true, last.Status == "inProgress")
				}
				c.btwRunning = last.Status == "inProgress"
				if !c.btwRunning {
					c.btw.Status, c.btw.Alert = last.Status, last.Status == "failed"
				}
				if last.Status == "completed" && len(c.btw.Answer) > 0 {
					c.btwCompletedAnswer = c.btw.Answer[len(c.btw.Answer)-1].Text
				}
			}
		}
		c.mu.Unlock()
	}
	if state.side != "" {
		c.refreshQueue(ctx, state.side)
	}
	if state.displayed.ID != "" {
		c.mu.Lock()
		c.inputThread, c.displayedThread = state.input, state.displayed.ID
		c.threadCallers[state.displayed.ID] = state.displayed.Caller
		c.mu.Unlock()
		for id, parent := range state.liveChildren {
			if err := c.resumeWithOwners(ctx, id, parent, c.subscribeChildThread); err != nil {
				return fmt.Errorf("restore live child %s: %w", id, err)
			}
		}
		if _, live := state.liveChildren[state.displayed.ID]; !live && state.displayed.ID != state.main && state.displayed.ID != state.side {
			c.reloadThreadTranscript(ctx, state.displayed.ID)
		}
	}
	return nil
}
