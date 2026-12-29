package launch

import (
	"cmp"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/modelprotocol/attachments"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/preview"
)

const directCommandTailLimit = 3

func directCommandTail(output string) ([]string, int) {
	if output == "" {
		return nil, 0
	}
	// Split only the visible suffix. Published tails outlive individual deltas.
	output = strings.TrimSuffix(output, "\n")
	omitted := max(0, strings.Count(output, "\n")+1-directCommandTailLimit)
	if omitted > 0 {
		start := len(output)
		for range directCommandTailLimit {
			start = strings.LastIndexByte(output[:start], '\n')
		}
		output = strings.Clone(output[start+1:])
	}
	lines := strings.Split(output, "\n")
	for i, line := range lines {
		lines[i] = textsanitize.Safe(directOutputLine(line), false)
	}
	return lines, omitted
}

func directOutputLines(output string) []string {
	if output == "" {
		return nil
	}
	lines := strings.Split(strings.TrimSuffix(output, "\n"), "\n")
	for i, line := range lines {
		lines[i] = textsanitize.MarkdownSource(directOutputLine(line))
	}
	return lines
}

func directOutputLine(line string) string {
	// CRLF ends the line; an earlier CR replaces the progress text on that line.
	line = strings.TrimSuffix(line, "\r")
	if at := strings.LastIndexByte(line, '\r'); at >= 0 {
		line = line[at+1:]
	}
	return line
}

// The native adapter has one output slot per record. Replace its version
// map rather than rewriting frames already handed to the renderer.
func (rec *directItemRecord) advanceOutput() {
	rec.entry.Outputs = map[int]int{1: rec.entry.Outputs[1] + 1}
}

func (c *directNativeConnection) handleServerMessage(msg appserver.Message) {
	if len(msg.ID) > 0 && msg.Method != "" {
		c.handleServerRequest(msg)
		return
	}
	c.handleNotification(msg)
}

func (c *directNativeConnection) setActiveInputTurnLocked(threadID, turnID string, startedAt *int64) {
	c.setFollowUpsLocked(threadID, nil)
	var since time.Time
	if startedAt != nil {
		since = time.Unix(*startedAt, 0)
	}
	if threadID == c.sideThread {
		if c.sideActiveTurn != turnID || !since.IsZero() {
			c.sideTurnSince = since
		}
		c.sideActiveTurn = turnID
		if c.sideFirstTurn == "" {
			c.sideFirstTurn = turnID
		}
	} else {
		c.unsubmittedStart = nil
		if c.activeTurn != turnID || !since.IsZero() {
			c.activeTurnSince = since
		}
		c.activeTurn = turnID
		c.resetPredictionLocked("")
	}
	c.busy = true
}

func directFinishedTurnStatus(status string, durationMS *int64) sessionpresentation.Label {
	switch status {
	case "completed":
		label := sessionpresentation.Label{Text: "Completed"}
		if durationMS != nil {
			label.Completion, label.CompletionKnown = time.Duration(*durationMS)*time.Millisecond, true
		}
		return label
	case "interrupted":
		return sessionpresentation.Label{Text: "Interrupted"}
	case "failed":
		return sessionpresentation.Label{Text: "Failed", Alert: true}
	}
	return sessionpresentation.Label{}
}

func (c *directNativeConnection) handleNotification(msg appserver.Message) {
	switch msg.Method {
	case "thread/awayMode/changed":
		var update directAwayUpdate
		if json.Unmarshal(msg.Params, &update) == nil {
			c.mu.Lock()
			if update.State.RootThreadID == c.mainThread || update.State.FamilyID == c.away.FamilyID {
				c.applyAwayStateLocked(update.State)
			}
			c.mu.Unlock()
		}

	case "turn/started":
		var p struct {
			ThreadID string `json:"threadId"`
			Turn     struct {
				ID        string `json:"id"`
				StartedAt *int64 `json:"startedAt"`
			} `json:"turn"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			switch threadID {
			case c.btwThread:
				c.btwRunning = true
				c.btwRetrying = false
			case c.mainThread, c.sideThread:
				c.setActiveInputTurnLocked(threadID, p.Turn.ID, p.Turn.StartedAt)
			default:
				if meta, ok := c.threadMeta[threadID]; ok && meta.childTurn.id != p.Turn.ID {
					meta.childTurn = directChildTurn{id: p.Turn.ID, status: sessionpresentation.Label{Running: true}}
					if p.Turn.StartedAt != nil {
						meta.childTurn.status.Started = time.Unix(*p.Turn.StartedAt, 0)
					}
					c.threadMeta[threadID] = meta
				}
			}
			c.clearOtherTurnDeliveryLocked(threadID, p.Turn.ID)
			c.clearRetryNoticeLocked(threadID, "")
			c.publishLocked()
			c.mu.Unlock()
		}

	case "turn/delivery/updated":
		var p struct {
			ThreadID string `json:"threadId"`
			TurnID   string `json:"turnId"`
			Status   string `json:"status"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			if c.applyTurnDeliveryLocked(cmp.Or(p.ThreadID, c.mainThread), p.TurnID, p.Status) {
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "error":
		var p struct {
			ThreadID  string             `json:"threadId"`
			TurnID    string             `json:"turnId"`
			Error     *binding.TurnError `json:"error"`
			WillRetry bool               `json:"willRetry"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			if p.WillRetry {
				if diagnostic := directTurnErrorText(p.Error); diagnostic != "" {
					if p.ThreadID != "" && p.ThreadID == c.btwThread {
						c.btw.Status, c.btw.Alert = diagnostic, false
						c.btwRetrying = true
						c.publishLocked()
					} else if threadID == c.mainThread || threadID == c.sideThread {
						if c.retryNotices == nil {
							c.retryNotices = make(map[string]directRetryNotice)
						}
						c.retryNotices[threadID] = directRetryNotice{threadID: threadID, turnID: p.TurnID, text: diagnostic}
						c.publishLocked()
					}
				}
			} else {
				cleared := c.clearRetryNoticeLocked(threadID, p.TurnID)
				projected := p.ThreadID != c.btwThread && c.projectTurnErrorLocked(p.ThreadID, p.TurnID, p.Error) != ""
				if cleared || projected {
					c.publishLocked()
				}
			}
			c.mu.Unlock()
		}

	case "turn/completed":
		var p struct {
			ThreadID string       `json:"threadId"`
			Turn     binding.Turn `json:"turn"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			c.finishSteerTurnLocked(directSteerTurnID{thread: threadID, turn: p.Turn.ID})
			wait := c.finishAgentWaitsLocked(threadID, p.Turn.ID, p.Turn.Status)
			elapsed := p.Turn.DurationMS
			if elapsed != nil && wait.Elapsed > 0 {
				elapsed = new(max(0, *elapsed-wait.Elapsed.Milliseconds()))
			}
			if first, ok := c.firstInputs[threadID]; ok && first.turnID == p.Turn.ID {
				delete(c.firstInputs, threadID)
			}
			for _, start := range c.inputTurnStarts {
				if start.threadID == threadID {
					start.completed = append(start.completed, p.Turn.ID)
				}
			}
			if p.ThreadID != "" && p.ThreadID == c.mainThread &&
				p.Turn.Status == "completed" && p.Turn.ID != c.prediction.turn &&
				(c.activeTurn == "" || p.Turn.ID == c.activeTurn) {
				c.resetPredictionLocked(p.Turn.ID)
			}
			switch threadID {
			case c.btwThread:
				c.btwRunning = false
				c.btwTail = nil
				c.btwRetrying = false
				c.btw.Status, c.btw.Alert = p.Turn.Status, p.Turn.Status == "failed"
				if p.Turn.Status == "completed" && len(c.btw.Answer) != 0 {
					c.btwCompletedAnswer = c.btw.Answer[len(c.btw.Answer)-1].Text
				} else if p.Turn.Error != nil && p.Turn.Error.Message != "" {
					c.btw.Status = textsanitize.Safe(p.Turn.Error.Message, false)
				}
			case c.sideThread:
				if c.sideActiveTurn == "" || c.sideActiveTurn == p.Turn.ID {
					c.sideActiveTurn = ""
					c.finishFollowUpsLocked(threadID, p.Turn.ID, p.Turn.Status)
					c.sideTurnStatus = directFinishedTurnStatus(p.Turn.Status, elapsed)
				}
				c.busy = c.activeTurn != "" || c.sideActiveTurn != ""
			case c.mainThread:
				if c.activeTurn == "" || c.activeTurn == p.Turn.ID {
					c.activeTurn = ""
					c.finishFollowUpsLocked(threadID, p.Turn.ID, p.Turn.Status)
					c.mainTurnStatus = directFinishedTurnStatus(p.Turn.Status, elapsed)
				}
				c.busy = c.activeTurn != "" || c.sideActiveTurn != ""
			default:
				if meta, ok := c.threadMeta[threadID]; ok && (!meta.childTurn.status.Running || meta.childTurn.id == p.Turn.ID) {
					meta.childTurn = directChildTurn{id: p.Turn.ID, status: directFinishedTurnStatus(p.Turn.Status, elapsed)}
					c.threadMeta[threadID] = meta
				}
			}
			if threadID != c.btwThread {
				diagnostic := c.projectTurnErrorLocked(threadID, p.Turn.ID, p.Turn.Error)
				if diagnostic != "" && (threadID == c.mainThread || threadID == c.sideThread) {
					c.setFeedbackLocked(diagnostic, true)
				}
			}
			c.clearTurnDeliveryLocked(threadID, p.Turn.ID)
			c.clearRetryNoticeLocked(threadID, p.Turn.ID)
			c.removeNativePreviewsLocked(func(edit preview.Preview) bool {
				return edit.Turn == p.Turn.ID && (p.ThreadID == "" || edit.Thread == p.ThreadID)
			})
			mainID := c.mainThread
			c.publishLocked()
			c.mu.Unlock()
			if mainID != "" {
				go c.refreshAuxiliary(c.ctx, mainID)
			}
		}

	case "item/started", "item/completed":
		var p struct {
			ThreadID string         `json:"threadId"`
			TurnID   string         `json:"turnId"`
			Item     jsontext.Value `json:"item"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && len(p.Item) > 0 {
			complete := msg.Method == "item/completed"
			c.mu.Lock()
			threadID := p.ThreadID
			if threadID == "" {
				threadID = c.mainThread
			}
			itemType := c.upsertWireItemLocked(threadID, p.TurnID, p.Item, complete)
			if directItemIsResponseProgress(p.Item, complete) {
				c.clearRetryNoticeLocked(threadID, p.TurnID)
			}
			mainID := c.mainThread
			c.publishLocked()
			c.mu.Unlock()
			if complete && mainID != "" {
				switch itemType {
				case "collabAgentToolCall", "subAgentActivity":
					go c.refreshSubtree(c.ctx, mainID)
				}
			}
		}

	case "item/agentMessage/delta":
		var p struct {
			ThreadID string         `json:"threadId"`
			TurnID   string         `json:"turnId"`
			ItemID   string         `json:"itemId"`
			Delta    string         `json:"delta"`
			UI       *directUIPatch `json:"ui"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && (p.Delta != "" || p.UI != nil) {
			c.mu.Lock()
			if p.ThreadID != "" && p.ThreadID == c.btwThread {
				if p.Delta != "" {
					c.btw.Append(p.ItemID, p.Delta, false)
					c.btwTail = nil
				}
				if !c.applyAgentUILocked(&c.btwTail, p.ThreadID, p.TurnID, p.ItemID, p.UI) && p.Delta == "" {
					c.mu.Unlock()
					return
				}
				if c.btwRetrying && c.btwRunning && !c.btw.Alert {
					c.btw.Status = "Running"
					c.btwRetrying = false
				}
			} else {
				threadID := p.ThreadID
				if threadID == "" {
					threadID = c.mainThread
				}
				c.clearRetryNoticeLocked(threadID, p.TurnID)
				msgKind := "final"
				if threadID == c.mainThread {
					msgKind = "text"
				}
				rec := c.ensureItemLocked(threadID, p.TurnID, p.ItemID, "agentMessage", msgKind)
				if rec.entry.ItemComplete && !rec.entry.Restored {
					c.mu.Unlock()
					return
				}
				if p.Delta != "" {
					rec.appendAgentText(p.Delta)
					rec.uiTail, rec.entry.DraftView = nil, ""
				}
				if !c.applyAgentUILocked(&rec.uiTail, threadID, p.TurnID, p.ItemID, p.UI) && p.Delta == "" {
					c.mu.Unlock()
					return
				}
				if rec.uiTail != nil {
					rec.entry.DraftView = rec.uiTail.View
				}
				rec.entry.ItemComplete, rec.entry.OutputComplete, rec.entry.Restored = false, false, false
				rec.entry.Live = true
				rec.entry.Running = true
				if p.Delta != "" {
					refreshProjectedValues(rec)
				}
				rec.entry.Revision++
			}
			c.publishLocked()
			c.mu.Unlock()
		}

	case "item/reasoning/summaryPartAdded":
		var p struct {
			ThreadID string `json:"threadId"`
			TurnID   string `json:"turnId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			if c.clearRetryNoticeLocked(cmp.Or(p.ThreadID, c.mainThread), p.TurnID) {
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "item/reasoning/summaryTextDelta":
		var p struct {
			ThreadID     string `json:"threadId"`
			TurnID       string `json:"turnId"`
			ItemID       string `json:"itemId"`
			Delta        string `json:"delta"`
			SummaryIndex int    `json:"summaryIndex"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.Delta != "" && p.SummaryIndex >= 0 {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			rec := c.ensureItemLocked(threadID, p.TurnID, p.ItemID, "reasoning", "reasoning")
			if !rec.entry.ItemComplete {
				c.clearRetryNoticeLocked(threadID, p.TurnID)
				for len(rec.reasoningSummary) <= p.SummaryIndex {
					rec.reasoningSummary = append(rec.reasoningSummary, "")
				}
				rec.reasoningSummary[p.SummaryIndex] += p.Delta
				rec.entry.Live = true
				rec.entry.Running = true
				refreshProjectedValues(rec)
				rec.entry.Revision++
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "item/commandExecution/outputDelta", "item/fileChange/outputDelta":
		var p struct {
			ThreadID string `json:"threadId"`
			TurnID   string `json:"turnId"`
			ItemID   string `json:"itemId"`
			Delta    string `json:"delta"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.Delta != "" {
			c.mu.Lock()
			threadID := p.ThreadID
			if threadID == "" {
				threadID = c.mainThread
			}
			rec := c.ensureItemLocked(threadID, p.TurnID, p.ItemID, "commandExecution", "tool")
			rec.output += p.Delta
			if len(rec.entry.Values) > 0 {
				rec.entry.Values = slices.Clone(rec.entry.Values)
				result := &rec.entry.Values[0]
				if rec.itemType == "commandExecution" {
					result = &rec.entry.Values[len(rec.entry.Values)-1]
				}
				result.Output = 1
				result.Tail, result.TailOmitted = directCommandTail(rec.output)
			}
			rec.advanceOutput()
			rec.entry.Revision++
			c.refreshCommandDetailsLocked(rec)
			c.updateProcessDetailsLocked()
			c.publishLocked()
			c.mu.Unlock()
		}

	case "thread/tokenUsage/updated":
		var p struct {
			ThreadID string          `json:"threadId"`
			Usage    directWireUsage `json:"tokenUsage"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			if target := cmp.Or(p.ThreadID, c.mainThread); target != "" {
				c.applyThreadUsageLocked(target, &p.Usage)
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "thread/activity/updated":
		var p struct {
			Root     string `json:"rootThreadId"`
			Thread   string `json:"threadId"`
			Activity string `json:"activity"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.Thread != "" {
			c.mu.Lock()
			if p.Root == c.mainThread || p.Thread == c.mainThread {
				meta := c.threadMeta[p.Thread]
				meta.activity, meta.activityLive = p.Activity, true
				c.threadMeta[p.Thread] = meta
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "thread/changes/updated":
		var p struct {
			Root   string `json:"rootThreadId"`
			Thread string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.Thread != "" {
			c.mu.Lock()
			mainID := c.mainThread
			displayed := cmp.Or(c.displayedThread, mainID)
			inFamily := (mainID != "" && (p.Root == mainID || p.Thread == mainID)) ||
				(c.family != nil && p.Root != "" && c.family.Root == p.Root) ||
				(displayed != "" && p.Thread == displayed)
			c.mu.Unlock()
			if inFamily {
				c.requestRosterCounts()
				if displayed != "" && (displayed == mainID || p.Thread == displayed) {
					c.requestChanges(displayed)
				}
			}
		}

	case "thread/skills/updated":
		var p struct {
			ThreadID string   `json:"threadId"`
			Names    []string `json:"names"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			c.observeThreadSkillsLocked(p.ThreadID, p.Names)
			c.publishLocked()
			c.mu.Unlock()
		}

	case "account/rateLimits/updated":
		var update struct {
			ThreadID   string                  `json:"threadId"`
			RateLimits directRateLimitSnapshot `json:"rateLimits"`
		}
		if json.Unmarshal(msg.Params, &update) != nil || update.ThreadID == "" {
			return
		}
		if id := update.RateLimits.ID; id != nil && *id != "" && *id != "codex" {
			return
		}
		c.mu.Lock()
		switch update.ThreadID {
		case c.mainThread:
			directObserveRateLimitSnapshot(c.rateLimits, update.RateLimits)
			c.publishLocked()
		case c.sideThread:
			directObserveRateLimitSnapshot(c.sideRateLimits, update.RateLimits)
			c.publishLocked()
		}
		c.mu.Unlock()

	case "thread/name/updated":
		var p struct {
			ThreadID   string `json:"threadId"`
			ThreadName string `json:"threadName"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			if p.ThreadID == c.mainThread && p.ThreadName != "" {
				c.title = p.ThreadName
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "thread/settings/updated":
		var p struct {
			ThreadID           string   `json:"threadId"`
			InstructionSources []string `json:"instructionSources"`
			ThreadSettings     *struct {
				Cwd                     string                   `json:"cwd"`
				ActivePermissionProfile *directPermissionProfile `json:"activePermissionProfile"`
				RemoteWriteGuard        *bool                    `json:"remoteWriteGuard"`
				ApprovalPolicy          jsontext.Value           `json:"approvalPolicy"`
				ApprovalsReviewer       string                   `json:"approvalsReviewer"`
				SandboxPolicy           directSandboxPolicy      `json:"sandboxPolicy"`
				Model                   string                   `json:"model"`
				ModelProvider           string                   `json:"modelProvider"`
				Effort                  *string                  `json:"effort"`
				ServiceTier             *string                  `json:"serviceTier"`
			} `json:"threadSettings"`
		}
		if json.Unmarshal(msg.Params, &p) != nil || p.ThreadSettings == nil {
			break
		}
		s := p.ThreadSettings
		c.mu.Lock()
		switch p.ThreadID {
		case c.mainThread:
			if p.InstructionSources != nil || s.Cwd != "" && s.Cwd != c.workspace {
				c.instructionSources = p.InstructionSources
			}
			c.workspace = cmp.Or(s.Cwd, c.workspace)
			c.remoteWriteGuard = s.RemoteWriteGuard
			c.permissionProfile = ""
			if s.ActivePermissionProfile != nil {
				c.permissionProfile = s.ActivePermissionProfile.ID
			}
			if len(s.ApprovalPolicy) > 0 {
				c.approvalPolicy = directApprovalLabel(s.ApprovalPolicy)
			}
			if s.ApprovalsReviewer != "" {
				c.approvalsReviewer = s.ApprovalsReviewer
			}
			c.sandboxPolicy = cmp.Or(s.SandboxPolicy.Type, c.sandboxPolicy)
			c.model = cmp.Or(s.Model, c.model)
			if s.ModelProvider != "" && s.ModelProvider != c.modelProvider {
				c.modelProvider = s.ModelProvider
				c.resetPredictionLocked(c.prediction.turn)
			}
			c.effort = ""
			if s.Effort != nil {
				c.effort = *s.Effort
				c.rememberEffortBeforePersistentLocked(c.mainThread, c.effort)
			}
			c.tier = ""
			if s.ServiceTier != nil {
				c.tier = *s.ServiceTier
			}
			c.rememberUnsubmittedSettingsLocked(s.ApprovalPolicy, s.ApprovalsReviewer)
			if c.isPermissionMenuLocked() {
				c.markCurrentPermissionsLocked(c.menu.Choices)
			}
			if c.isApprovalMenuLocked() {
				c.markCurrentApprovalLocked(c.menu.Choices)
			}
			if c.panel != nil && c.panelKind == "status" {
				c.updateOpenStatusPanelLocked(c.panel.ID)
			} else {
				c.publishLocked()
			}
		case c.sideThread:
			c.observeThreadMetaLocked(p.ThreadID, directWireThread{}, "", "", "", s.Cwd, false)
			c.sideModel = cmp.Or(s.Model, c.sideModel)
			c.sideEffort = ""
			if s.Effort != nil {
				c.sideEffort = *s.Effort
				c.rememberEffortBeforePersistentLocked(c.sideThread, c.sideEffort)
			}
			c.publishLocked()
		default:
			if p.ThreadID != "" {
				if c.threadMeta == nil {
					c.threadMeta = make(map[string]directThreadMeta)
				}
				meta := c.threadMeta[p.ThreadID]
				meta.cwd = cmp.Or(s.Cwd, meta.cwd)
				meta.model = cmp.Or(s.Model, meta.model)
				meta.effort = ""
				if s.Effort != nil {
					meta.effort = *s.Effort
				}
				meta.tier = ""
				if s.ServiceTier != nil {
					meta.tier = *s.ServiceTier
				}
				meta.hasSettings = true
				c.threadMeta[p.ThreadID] = meta
				if p.ThreadID == c.displayedThread {
					c.publishLocked()
				}
			}
		}
		c.mu.Unlock()

	case "skills/changed":
		c.mu.Lock()
		c.invalidateSkillsLocked()
		c.publishLocked()
		c.mu.Unlock()

	case "thread/queue/changed":
		var p struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			target := p.ThreadID
			if target == "" {
				target = c.mainThread
			}
			hasQueue := c.queueForThreadLocked(target) != nil
			c.mu.Unlock()
			if hasQueue && c.wire != nil {
				go c.refreshQueue(c.ctx, target)
			}
		}

	case "hook/started", "hook/completed":
		var p struct {
			ThreadID string        `json:"threadId"`
			TurnID   string        `json:"turnId"`
			Run      directHookRun `json:"run"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.Run.ID != "" {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			c.upsertHookRunLocked(threadID, p.TurnID, p.Run, msg.Method == "hook/completed")
			c.publishLocked()
			c.mu.Unlock()
		}

	case "item/fileChange/patchUpdated":
		var p struct {
			ThreadID string             `json:"threadId"`
			TurnID   string             `json:"turnId"`
			ItemID   string             `json:"itemId"`
			Changes  []nativeFileChange `json:"changes"`
			Complete bool               `json:"complete"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			threadID := cmp.Or(p.ThreadID, c.mainThread)
			trackedTurn := threadID == c.mainThread || threadID == c.sideThread
			item := c.itemsByID[directItemKey{threadID, p.ItemID}]
			if (!trackedTurn || c.activeTurnForLocked(threadID) == p.TurnID) &&
				(item == nil || item.entry.Completed.IsZero()) {
				c.setNativeFilePreviewLocked(threadID, p.TurnID, p.ItemID, p.Changes, true, p.Complete)
				c.publishLocked()
			}
			c.mu.Unlock()
		}

	case "account/updated":
		c.mu.Lock()
		c.cachedAccount = nil
		c.cachedAccountReady = false
		c.cachedRequiresOpenaiAuth = false
		c.cachedAccountErr = ""
		c.resetPredictionLocked(c.prediction.turn)
		c.publishLocked()
		c.mu.Unlock()

	case "thread/reverted":
		var p struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			target := cmp.Or(p.ThreadID, c.mainThread)
			if target != "" && (target == c.mainThread || target == c.sideThread) {
				c.setFollowUpsLocked(target, nil)
				if target == c.mainThread {
					c.resetPredictionLocked("")
				}
				c.publishLocked()
			}
			c.mu.Unlock()
			if target != "" {
				go func() {
					c.reloadThreadTranscript(c.ctx, target)
					c.requestChanges(target)
					c.requestRosterCounts()
				}()
			}
		}

	case "thread/started", "thread/status/changed":
		c.mu.Lock()
		mainID := c.mainThread
		c.mu.Unlock()
		if mainID != "" {
			go c.refreshSubtree(c.ctx, mainID)
		}

	case "thread/backgroundTerminals/changed":
		var p struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.ThreadID != "" {
			c.mu.Lock()
			root := c.mainThread
			inFamily := p.ThreadID == root || c.family != nil && c.family.Root == root && slices.Contains(c.family.Threads, p.ThreadID)
			if inFamily {
				c.invalidateProcessListLocked(p.ThreadID)
			}
			c.mu.Unlock()
			if inFamily {
				go func() { _ = c.refreshProcesses(c.ctx, root) }()
			}
		}

	case "thread/archived":
		var p struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.ThreadID != "" {
			c.mu.Lock()
			archivedMain := p.ThreadID == c.mainThread
			if archivedMain && !c.archived {
				c.archived = true
				c.publishLocked()
			}
			c.mu.Unlock()
			if archivedMain {
				c.finish(&sessionapi.NativeExit{Code: 0})
			}
		}

	case "thread/closed":
		var p struct {
			ThreadID string `json:"threadId"`
		}
		if json.Unmarshal(msg.Params, &p) == nil && p.ThreadID != "" {
			c.mu.Lock()
			if meta, ok := c.threadMeta[p.ThreadID]; ok {
				meta.loaded = false
				meta.activity, meta.activityLive = "", false
				meta.childTurn = directChildTurn{}
				c.threadMeta[p.ThreadID] = meta
			}
			delete(c.subscribedChildren, p.ThreadID)
			c.invalidateProcessListLocked(p.ThreadID)
			c.processes = slices.DeleteFunc(c.processes, func(process sessionpresentation.Process) bool {
				if process.Thread != p.ThreadID {
					return false
				}
				delete(c.processStarted, processPageID(process))
				return true
			})
			c.updateProcessDetailsLocked()
			c.publishLocked()
			c.mu.Unlock()
		}

	case "item/approval/updated":
		var p struct {
			ThreadID string `json:"threadId"`
			TurnID   string `json:"turnId"`
			ItemID   string `json:"itemId"`
			Approval string `json:"approval"`
		}
		if json.Unmarshal(msg.Params, &p) == nil {
			c.mu.Lock()
			c.noteItemApprovalLocked(directApprovalItemKey{p.ThreadID, p.TurnID, p.ItemID}, p.Approval)
			c.publishLocked()
			c.mu.Unlock()
		}

	case "serverRequest/resolved":
		if resolved, err := binding.DecodeResolvedRequest(msg.Params); err == nil {
			key := string(resolved.RequestID)
			c.mu.Lock()
			if req, exists := c.requests[key]; exists {
				delete(c.requests, key)
				c.requestOrder = slices.DeleteFunc(c.requestOrder, func(id string) bool { return id == key })
				if req.approval != nil {
					c.touchApprovalItemLocked(req.approvalItemKey())
				}
				c.releaseIdleChildSubscriptionLocked(req.threadID)
				c.publishLocked()
			}
			c.mu.Unlock()
		}
	}
}

func (c *directNativeConnection) handleServerRequest(msg appserver.Message) {
	key := string(msg.ID)
	req := &directPendingServerRequest{
		id:        slices.Clone(msg.ID),
		method:    msg.Method,
		rawParams: slices.Clone(msg.Params),
	}

	switch msg.Method {
	case "item/commandExecution/requestApproval", "item/fileChange/requestApproval", "item/permissions/requestApproval", "shellGuard/requestApproval":
		req.shellGuard = msg.Method == "shellGuard/requestApproval"
		view := decodeDirectApprovalView(key, msg.Method, msg.Params)
		req.threadID = view.Thread
		req.turnID = view.Turn
		req.itemID = view.Item
		req.approval = &view

	case "item/tool/requestUserInput":
		call := decodeDirectQuestionCall(key, msg.Params)
		req.threadID = call.Thread
		req.turnID = call.Turn
		req.itemID = call.Item
		req.question = &call

	case "shellGuard/requestSecret":
		req.secret = true
		req.shellGuard = true
		call := decodeDirectSecretCall(key, msg.Params)
		req.threadID = call.Thread
		req.question = &call

	default:
		_ = c.wire.RespondError(c.ctx, msg.ID, -32601, "unsupported terminal client server request: "+msg.Method)
		return
	}

	c.mu.Lock()
	if _, exists := c.requests[key]; !exists {
		c.requestOrder = append(c.requestOrder, key)
	}
	c.requests[key] = req
	if req.approval != nil {
		c.touchApprovalItemLocked(req.approvalItemKey())
	}
	c.publishLocked()
	c.mu.Unlock()
}

func (c *directNativeConnection) touchApprovalItemLocked(key directApprovalItemKey) {
	if rec := c.itemsByID[directItemKey{key.thread, key.item}]; rec != nil && rec.turnID == key.turn {
		rec.entry.Revision++
		c.refreshApprovalDetailsLocked(rec)
	}
}

func (c *directNativeConnection) noteItemApprovalLocked(key directApprovalItemKey, outcome string) {
	var label string
	switch outcome {
	case "approved":
		label = "Approved"
	case "approvedForSession":
		label = "Approved for this session"
	case "denied":
		label = "Denied"
	default:
		return
	}
	if c.itemApprovals == nil {
		c.itemApprovals = make(map[directApprovalItemKey]string)
	}
	if c.itemApprovals[key] != label {
		c.itemApprovals[key] = label
		c.touchApprovalItemLocked(key)
	}
}

func decodeDirectApprovalView(id, method string, params jsontext.Value) prompt.ApprovalView {
	view := prompt.ApprovalView{
		ID: id,
		Choices: []prompt.Choice{
			{ID: 0, Label: "Allow", Approve: true},
		},
	}
	allowForSession := true
	if decoded, err := binding.DecodeApprovalRequest(params); err == nil {
		allowForSession = method != "item/fileChange/requestApproval" ||
			(decoded.Reason == nil && decoded.GrantRoot == nil)
		view.Thread = decoded.ThreadID
		view.Turn = decoded.TurnID
		view.Item = decoded.ItemID
		view.Subject = decoded.Command
		if decoded.Reason != nil && *decoded.Reason != "" {
			view.Details = append(view.Details, *decoded.Reason)
		}
		if decoded.GrantRoot != nil && *decoded.GrantRoot != "" {
			view.Details = append(view.Details, "Grant root: "+*decoded.GrantRoot)
		}
	}
	switch method {
	case "item/commandExecution/requestApproval":
		view.Title = "Approve command"
	case "item/fileChange/requestApproval":
		view.Title = "Approve file change"
	case "item/permissions/requestApproval":
		view.Title = "Approve permissions"
		var permEnv struct {
			Permissions jsontext.Value `json:"permissions"`
		}
		if json.Unmarshal(params, &permEnv) == nil && len(permEnv.Permissions) > 0 {
			var profile struct {
				FileSystem *struct {
					Read  []string `json:"read"`
					Write []string `json:"write"`
				} `json:"fileSystem"`
				Network *struct {
					Enabled bool `json:"enabled"`
				} `json:"network"`
			}
			added := false
			if json.Unmarshal(permEnv.Permissions, &profile) == nil {
				if fs := profile.FileSystem; fs != nil {
					if len(fs.Read) > 0 {
						view.Details = append(view.Details, "Read: "+strings.Join(fs.Read, ", "))
						added = true
					}
					if len(fs.Write) > 0 {
						view.Details = append(view.Details, "Write: "+strings.Join(fs.Write, ", "))
						added = true
					}
				}
				if net := profile.Network; net != nil && net.Enabled {
					view.Details = append(view.Details, "Network access: enabled")
					added = true
				}
			}
			if !added && string(permEnv.Permissions) != "{}" && string(permEnv.Permissions) != "null" {
				view.Details = append(view.Details, "Permissions: "+string(permEnv.Permissions))
			}
		}
	case "shellGuard/requestApproval":
		allowForSession = false
		view.Title = "Approve guarded shell command"
		var sg struct {
			ThreadID   string   `json:"threadId"`
			TurnID     string   `json:"turnId"`
			ItemID     string   `json:"itemId"`
			Kind       string   `json:"kind"`
			Cwd        string   `json:"cwd"`
			Executable string   `json:"executable"`
			Argv       []string `json:"argv"`
			Command    string   `json:"command"`
			Summary    string   `json:"summary"`
			Reason     string   `json:"reason"`
		}
		if json.Unmarshal(params, &sg) == nil {
			allowForSession = sg.Kind == "remoteWrite"
			if sg.ThreadID != "" {
				view.Thread = sg.ThreadID
			}
			if sg.TurnID != "" {
				view.Turn = sg.TurnID
			}
			if sg.ItemID != "" {
				view.Item = sg.ItemID
			}
			if cmd := formatShellGuardCommand(sg.Executable, sg.Argv); cmd != "" {
				view.Subject = cmd
			} else if sg.Command != "" {
				view.Subject = sg.Command
			}
			if sg.Kind != "" {
				view.Details = append(view.Details, "Kind: "+sg.Kind)
			}
			if sg.Cwd != "" {
				view.Details = append(view.Details, "Directory: "+sg.Cwd)
			}
			if sg.Summary != "" {
				view.Details = append(view.Details, sg.Summary)
			}
			if sg.Reason != "" {
				view.Details = append(view.Details, sg.Reason)
			}
		}
	}
	if allowForSession {
		view.Choices = append(view.Choices, prompt.Choice{ID: 1, Label: "Allow for session", Approve: true, Session: true, Lasting: true})
	}
	view.Choices = append(view.Choices, prompt.Choice{ID: len(view.Choices), Label: "Deny", Deny: true})
	return view
}

func formatShellGuardCommand(executable string, argv []string) string {
	if executable == "" && len(argv) == 0 {
		return ""
	}
	parts := make([]string, 0, len(argv)+1)
	if executable != "" {
		if len(argv) > 0 && (argv[0] == executable || argv[0] == filepath.Base(executable)) {
			parts = append(parts, argv...)
		} else {
			parts = append(parts, executable)
			parts = append(parts, argv...)
		}
	} else {
		parts = append(parts, argv...)
	}
	return strings.Join(parts, " ")
}

func decodeDirectQuestionCall(id string, params jsontext.Value) prompt.CallView {
	call := prompt.CallView{ID: id, Sync: true}
	if decoded, err := binding.DecodeQuestionRequest(params); err == nil {
		call.Thread = decoded.ThreadID
		call.Turn = decoded.TurnID
		call.Item = decoded.ItemID
		for _, q := range decoded.Questions {
			call.Questions = append(call.Questions, directQuestionView(q))
		}
	}
	return call
}

func decodeDirectSecretCall(id string, params jsontext.Value) prompt.CallView {
	var sg struct {
		ThreadID   string   `json:"threadId"`
		TurnID     string   `json:"turnId"`
		ItemID     string   `json:"itemId"`
		Kind       string   `json:"kind"`
		Cwd        string   `json:"cwd"`
		Executable string   `json:"executable"`
		Argv       []string `json:"argv"`
		Prompt     string   `json:"prompt"`
		Command    string   `json:"command"`
	}
	_ = json.Unmarshal(params, &sg)
	text := sg.Prompt
	if text == "" {
		switch sg.Kind {
		case "sudoPassword":
			text = "Enter sudo password"
		case "gpgPassphrase":
			text = "Enter GPG passphrase"
		default:
			text = "Enter secret"
		}
	}
	cmd := formatShellGuardCommand(sg.Executable, sg.Argv)
	if cmd == "" {
		cmd = sg.Command
	}
	if cmd != "" {
		text += " (" + cmd + ")"
	}
	return prompt.CallView{
		ID:     id,
		Sync:   true,
		Thread: sg.ThreadID,
		Turn:   sg.TurnID,
		Item:   sg.ItemID,
		Questions: []prompt.QuestionView{{
			ID:     "secret",
			Header: "Secret required",
			Text:   text,
			Secret: true,
		}},
	}
}

func (c *directNativeConnection) findRecordBySeqLocked(threadID string, seq uint64) *directItemRecord {
	if seq == 0 {
		return nil
	}
	for _, rec := range c.items[threadID] {
		if rec.seq == seq {
			return rec
		}
	}
	return nil
}

func (c *directNativeConnection) ensureItemLocked(threadID, turnID, itemID, itemType, kind string) *directItemRecord {
	key := directItemKey{threadID, itemID}
	if itemID != "" {
		if rec, ok := c.itemsByID[key]; ok {
			return rec
		}
	}
	c.seq++
	agent := c.threadCallers[threadID]
	if threadID == "" || threadID == c.mainThread || agent == "" || agent == "/root" {
		if kind == "user" {
			agent = "You"
		} else {
			agent = "Main"
		}
	}
	rec := &directItemRecord{
		id:       itemID,
		threadID: threadID,
		turnID:   turnID,
		itemType: itemType,
		seq:      c.seq,
		entry: activity.Entry{
			Facts: activity.Facts{
				Seq:      c.seq,
				Agent:    agent,
				Kind:     kind,
				Observed: time.Now(),
			},
			Revision: 1,
		},
	}
	if kind == "user" {
		c.clearOtherTurnDeliveryLocked(threadID, "")
	}
	c.items[threadID] = append(c.items[threadID], rec)
	if itemID != "" {
		c.itemsByID[key] = rec
	}
	return rec
}

func (c *directNativeConnection) latestUserItemLocked(threadID string) *directItemRecord {
	records := c.items[threadID]
	for i := len(records) - 1; i >= 0; i-- {
		if records[i].entry.Kind == "user" {
			return records[i]
		}
	}
	return nil
}

func (c *directNativeConnection) applyTurnDeliveryLocked(threadID, turnID, status string) bool {
	if threadID == "" || turnID == "" || (status != "delivered" && status != "read") {
		return false
	}
	rec := c.latestUserItemLocked(threadID)
	if rec == nil || rec.turnID != turnID {
		return false
	}
	current := rec.entry.DeliveryStatus
	if current == "read" || current == status {
		return false
	}
	rec.entry.DeliveryStatus = status
	rec.entry.Revision++
	return true
}

func (c *directNativeConnection) clearTurnDeliveryLocked(threadID, turnID string) bool {
	changed := false
	for _, rec := range c.items[threadID] {
		if rec.entry.DeliveryStatus == "" || (turnID != "" && rec.turnID != turnID) {
			continue
		}
		rec.entry.DeliveryStatus = ""
		rec.entry.Revision++
		changed = true
	}
	return changed
}

func (c *directNativeConnection) clearOtherTurnDeliveryLocked(threadID, keepTurnID string) bool {
	changed := false
	for _, rec := range c.items[threadID] {
		if rec.entry.DeliveryStatus == "" || (keepTurnID != "" && rec.turnID == keepTurnID) {
			continue
		}
		rec.entry.DeliveryStatus = ""
		rec.entry.Revision++
		changed = true
	}
	return changed
}

// Restore the delegate footer without replacing a turn event received during
// the transcript request.
func (c *directNativeConnection) restoreChildTurnLocked(threadID string, thread directWireThread, before directChildTurn) {
	meta := c.threadMeta[threadID]
	if meta.childTurn != before {
		return
	}
	if !meta.activityLive && thread.Extra.Activity != "" {
		meta.activity = thread.Extra.Activity
	}
	meta.childTurn = directChildTurn{}
	if turns := thread.Turns; len(turns) > 0 {
		last := turns[len(turns)-1]
		meta.childTurn.id = last.ID
		if last.Status == "inProgress" {
			meta.childTurn.status.Running = true
			if last.StartedAt != nil {
				meta.childTurn.status.Started = time.Unix(*last.StartedAt, 0)
			}
		} else {
			meta.childTurn.status = directFinishedTurnStatus(last.Status, last.DurationMS)
		}
	}
	c.threadMeta[threadID] = meta
}

func (c *directNativeConnection) hydrateThreadTurnsLocked(threadID string, turns []directWireTurn) {
	delete(c.threadSkillReads, threadID)
	delete(c.agentWaits, threadID)
	preservedSeq := make(map[string]uint64, len(c.items[threadID]))
	for _, rec := range c.items[threadID] {
		if rec.asyncQuestion != nil {
			for _, q := range rec.asyncQuestion.Questions {
				delete(c.asyncQuestionRefs, directItemKey{threadID, q.ID})
			}
		}
		if rec.id != "" {
			preservedSeq[rec.id] = rec.seq
			delete(c.itemsByID, directItemKey{threadID, rec.id})
		}
	}
	c.items[threadID] = nil
	c.setFollowUpsLocked(threadID, nil)
	for _, turn := range turns {
		for _, rawItem := range turn.Items {
			c.projectWireItemLocked(threadID, turn.ID, rawItem, true, turn.Status == "inProgress")
		}
		if turn.Status != "inProgress" {
			c.finishAgentWaitsLocked(threadID, turn.ID, turn.Status)
		}
		c.projectTurnErrorLocked(threadID, turn.ID, turn.Error)
	}
	if n := len(turns); n > 0 {
		last := turns[n-1]
		c.finishFollowUpsLocked(threadID, last.ID, last.Status)
	}
	c.requestOrder = slices.DeleteFunc(c.requestOrder, func(id string) bool {
		req := c.requests[id]
		if req != nil && req.threadID == threadID && req.question != nil && !req.question.Sync &&
			c.itemsByID[directItemKey{threadID, req.itemID}] == nil {
			delete(c.requests, id)
			return true
		}
		return false
	})
	var preservedQuestionSeq map[uint64]uint64
	for _, rec := range c.items[threadID] {
		rec.entry.Restored = true
		if prevSeq, ok := preservedSeq[rec.id]; ok {
			if rec.asyncQuestion != nil {
				if preservedQuestionSeq == nil {
					preservedQuestionSeq = make(map[uint64]uint64)
				}
				preservedQuestionSeq[rec.seq] = prevSeq
			}
			rec.seq = prevSeq
			rec.entry.Seq = prevSeq
			activity.Identify(rec.entry.Values, prevSeq)
		}
	}
	for _, rec := range c.items[threadID] {
		if seq, ok := preservedQuestionSeq[rec.entry.Question]; ok {
			rec.entry.Question = seq
		}
	}
}

// projectTurnErrorLocked shares one row for the live notification, completion,
// and the retained native turn. The full diagnostic stays in its detail value.
func directTurnErrorText(failure *binding.TurnError) string {
	if failure == nil || failure.Message == "" {
		return ""
	}
	diagnostic := failure.Message
	if failure.AdditionalDetails != "" {
		diagnostic += " · " + failure.AdditionalDetails
	}
	return textsanitize.Safe(diagnostic, false)
}

func (c *directNativeConnection) clearRetryNoticeLocked(threadID, turnID string) bool {
	if len(c.retryNotices) == 0 {
		return false
	}
	if threadID == "" {
		clear(c.retryNotices)
		return true
	}
	notice, ok := c.retryNotices[threadID]
	if !ok || notice.text == "" {
		return false
	}
	if turnID != "" && notice.turnID != "" && notice.turnID != turnID {
		return false
	}
	delete(c.retryNotices, threadID)
	return true
}

func directItemIsResponseProgress(raw jsontext.Value, complete bool) bool {
	var item struct {
		Type   string `json:"type"`
		Source string `json:"source"`
	}
	if json.Unmarshal(raw, &item) != nil {
		return false
	}
	if complete {
		return item.Type == "agentMessage" || item.Type == "reasoning"
	}
	switch item.Type {
	case "agentMessage", "reasoning", "webSearch", "fileChange", "imageView", "imageGeneration",
		"mcpToolCall", "collabAgentToolCall", "dynamicToolCall":
		return true
	case "commandExecution":
		return item.Source != "userShell"
	}
	return false
}

func (c *directNativeConnection) hasPendingRequestForThreadLocked(threadID string) bool {
	if threadID == "" {
		return false
	}
	for _, req := range c.requests {
		if req != nil && req.threadID == threadID && (req.approval != nil || c.questionAvailableLocked(req)) {
			return true
		}
	}
	return false
}

func (c *directNativeConnection) projectTurnErrorLocked(threadID, turnID string, failure *binding.TurnError) string {
	diagnostic := directTurnErrorText(failure)
	if diagnostic == "" || threadID == "" || turnID == "" {
		return ""
	}
	rec := c.ensureItemLocked(threadID, turnID, "native:turn-error:"+threadID+":"+turnID, "error", "error")
	if rec.entry.Completed.IsZero() {
		rec.entry.Completed = rec.entry.Observed
		rec.entry.ItemComplete = true
	}
	projectDirectError(rec, diagnostic)
	rec.entry.Revision++
	return diagnostic
}

func projectDirectError(rec *directItemRecord, diagnostic string) {
	rec.entry.Text = activity.ErrorPreview(diagnostic)
	rec.entry.Values = (activity.ItemContent{Facts: rec.entry.Facts, ErrorDetail: diagnostic}).Values()
}

// upsertWireItemLocked maps native mekugi-app-server ThreadItem payloads
// directly into activity.Entry publications. Unknown / server-owned inline card
// item payloads render directly from their server fields without Go backend state.
func (c *directNativeConnection) upsertWireItemLocked(threadID, turnID string, raw jsontext.Value, complete bool) string {
	return c.projectWireItemLocked(threadID, turnID, raw, complete, false)
}

func (c *directNativeConnection) projectWireItemLocked(threadID, turnID string, raw jsontext.Value, complete, liveSnapshot bool) string {
	var fields map[string]jsontext.Value
	if err := json.Unmarshal(raw, &fields); err != nil {
		return ""
	}
	itemType := decodeJSONString(fields["type"])
	itemID := decodeJSONString(fields["id"])
	var tail *directUITail
	if itemType == "agentMessage" && (!complete || liveSnapshot) {
		tail = directSnapshotTail(itemID, fields["ui"])
		if tail != nil {
			complete = false
		}
	}
	if threadID != "" && threadID == c.btwThread {
		if itemType == "agentMessage" {
			c.btwTail = tail
			if text := decodeJSONString(fields["text"]); text != "" {
				c.btw.Append(itemID, text, complete)
			}
		}
		return itemType
	}

	kind := "tool"
	var asyncQuestions []binding.Question
	nativeID := itemID
	switch itemType {
	case "userMessage":
		kind = "user"
		if clientID := decodeJSONString(fields["clientId"]); clientID != "" {
			c.commitSteerLocked(directSteerTurnID{thread: threadID, turn: turnID}, clientID)
		}
	case "agentMessage":
		if decodeJSONString(fields["delivery"]) == "async" &&
			json.Unmarshal(fields["questions"], &asyncQuestions) == nil && len(asyncQuestions) > 0 && asyncQuestions[0].ID != "" {
			kind = "question"
			// A retained history view may assign different wire item IDs.
			itemID = "native:async-question:" + asyncQuestions[0].ID
		} else if threadID == "" || threadID == c.mainThread {
			kind = "text"
		} else {
			kind = "final"
		}
	case "agentMail":
		switch decodeJSONString(fields["kind"]) {
		case "message":
			kind = "reply"
		case "assignment":
			kind = "assignment"
		case "reply", "failed", "interrupted":
			kind = "final"
		default:
			return itemType
		}
	case "reasoning":
		kind = "reasoning"
	case "contextCompaction", "contextResetOutcome":
		kind = "compaction"
	case "agentSideQuestion":
		kind = "progress"
	case "hookRun", "hookPrompt":
		kind = "hook"
	case "commandExecution":
		if isDirectOmittedCommand(fields) {
			return itemType
		}
	case "functionCallOutput":
		// The browser resolves retained Code Mode images by digest over HTTP.
		if strings.HasPrefix(itemID, "code-mode-image:") && decodeJSONString(fields["namespace"]) == "functions" &&
			decodeJSONString(fields["name"]) == "image" {
			return itemType
		}
		if decodeJSONString(fields["namespace"]) == "context" && slices.Contains([]string{"attachments", "preload"}, decodeJSONString(fields["name"])) {
			kind = "attachments"
		}
		if decodeJSONString(fields["namespace"]) == "functions" &&
			decodeJSONString(fields["name"]) == "exec" && strings.HasPrefix(itemID, "code-mode-error:") {
			kind = "error"
			// A provider call ID is scoped to a turn, and forks may retain it.
			itemID = "native:tool-error:" + threadID + ":" + turnID + ":" + itemID
		}
		if decodeJSONString(fields["namespace"]) == "functions" &&
			decodeJSONString(fields["name"]) == "figure" && strings.HasPrefix(itemID, "code-mode-figure:") {
			kind = "figure"
			itemID = "native:figure:" + threadID + ":" + turnID + ":" + itemID
		}
		if decodeJSONString(fields["namespace"]) == "functions" &&
			decodeJSONString(fields["name"]) == "figure_help" && strings.HasPrefix(itemID, "code-mode-figure-help:") {
			kind = "figure_help"
			itemID = "native:figure-help:" + threadID + ":" + turnID + ":" + itemID
		}
	}

	rec := c.ensureItemLocked(threadID, turnID, itemID, itemType, kind)
	if approval := decodeJSONString(fields["approval"]); approval != "" {
		c.noteItemApprovalLocked(directApprovalItemKey{threadID, turnID, itemID}, approval)
	}
	if itemType == "collabAgentToolCall" && !complete && !rec.waitCompleted.IsZero() {
		return itemType // A delayed start cannot replace a settled wait.
	}
	if itemType == "agentMessage" && !complete && kind != "question" && rec.uiTail != nil &&
		decodeJSONString(fields["text"]) == "" && (tail == nil || tail.Revision <= rec.uiTail.Revision) {
		return itemType // A queued start can predate the resumed live snapshot.
	}
	rec.entry.Kind = kind
	rec.entry.Live = !complete
	rec.entry.Running = !complete
	rec.entry.ItemComplete = complete
	if complete {
		rec.entry.Completed = time.Now()
		rec.entry.OutputComplete = true
	}

	if kind == "attachments" {
		rec.entry.Values = rec.projectSources(fields)
		rec.entry.Revision++
		return itemType
	}
	if kind == "error" {
		diagnostic := "exec script failed"
		if errorText := decodeJSONString(fields["output"]); strings.TrimSpace(errorText) != "" {
			diagnostic += ": " + errorText
		}
		projectDirectError(rec, diagnostic)
		rec.entry.Revision++
		return itemType
	}
	if kind == "figure" {
		rec.entry.Kind = "text"
		figure := figureview.Parse(decodeJSONString(fields["output"]))
		rec.entry.Text = figure.Heading
		rec.entry.Values = []activity.Value{{Kind: "figure", Body: figure.Heading, Figure: figure}}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Revision++
		return itemType
	}
	if kind == "figure_help" {
		rec.entry.Kind = "tool"
		rec.entry.Values = []activity.Value{{
			Content: activityfeed.Content{Kind: "op", Verb: "Checked", Label: "visualization capabilities"},
			Exited:  true,
		}}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Revision++
		return itemType
	}

	switch itemType {
	case "userMessage":
		if first, ok := c.firstInputs[threadID]; ok && first.clientID == decodeJSONString(fields["clientId"]) {
			rec.seq, rec.entry.Seq = first.entry.Seq, first.entry.Seq
			rec.entry.Observed = first.entry.Observed
			// Replace the first displayed row, even if pre-turn work arrived first.
			records := c.items[threadID]
			index := slices.Index(records, rec)
			copy(records[1:index+1], records[:index])
			records[0] = rec
			delete(c.firstInputs, threadID)
		}
		spilledPath := decodeJSONString(fields["spilledPath"])
		var parts []directUserMessagePart
		if json.Unmarshal(fields["content"], &parts) == nil {
			if anchor, summary, unmatched, recognized := c.observeQuestionReplyLocked(threadID, parts); recognized {
				rec.entry.Text, rec.entry.Spans = unmatched, nil
				if unmatched == "" {
					rec.entry.Kind = "question_reply"
					rec.entry.Question = anchor
					rec.entry.Text = summary
				}
			} else if spilledPath != "" {
				rec.entry.Text, rec.entry.Spans = projectSpilledUserMessage(spilledPath, parts)
				fullText, preview, meta := summarizeSpilledUserMessage(parts)
				rec.spilledText, rec.spilledMeta = fullText, meta
				rec.entry.SpilledPreview, rec.entry.SpilledMeta = preview, meta
			} else {
				rec.entry.Text, rec.entry.Spans = projectUserMessage(parts)
				rec.spilledText, rec.spilledMeta = "", ""
				rec.entry.SpilledPreview, rec.entry.SpilledMeta = "", ""
			}
		}
	case "agentMessage":
		rec.uiTail, rec.entry.DraftView = tail, ""
		rec.entry.Restored = false
		if tail != nil {
			rec.entry.DraftView = tail.View
		}
		if kind == "question" {
			rec.entry.QuestionBody = directQuestionBody(decodeJSONString(fields["text"]), asyncQuestions[0].Question)
			c.observeAsyncQuestionsLocked(rec, nativeID, asyncQuestions)
			break
		}
		text := decodeJSONString(fields["text"])
		if text == "" {
			text = rec.entry.Text + rec.followUpTail
		}
		rec.entry.Text, rec.followUpTail, rec.followUps = text, "", nil
		phase := decodeJSONString(fields["phase"])
		if complete && (phase == "" || phase == "final_answer") && decodeJSONString(fields["delivery"]) != "async" {
			rec.entry.Text, rec.followUps = splitFollowUps(text, threadID, turnID)
		}
		refreshProjectedValues(rec)
	case "agentMail":
		rec.completionActivityID = decodeJSONString(fields["completionActivityId"])
		sender := c.agentEndpointLocked(decodeJSONString(fields["sender"]))
		rec.entry.Agent = sender
		rec.entry.Delivered = true
		rec.entry.Text = decodeJSONString(fields["text"])
		recipient := decodeJSONString(fields["recipient"])
		if threadID == c.sideThread && recipient == "/root" {
			recipient = sessionpresentation.SideCaller
		}
		if kind == "assignment" {
			rec.entry.Assignment = rec.entry.Text != ""
			rec.entry.AssignmentTo = recipient
			rec.entry.AssignmentText = rec.entry.Text
		}
		valueKind, label := "message", ""
		body := textsanitize.MarkdownSource(rec.entry.Text)
		if kind == "final" {
			valueKind = "final"
			switch mailKind := decodeJSONString(fields["kind"]); mailKind {
			case "failed", "interrupted":
				rec.entry.Outcome = mailKind
			case "reply":
				if strings.TrimSpace(body) == "" {
					body = ""
					rec.entry.Text = ""
					label = "finished · no response"
				}
			}
		}
		rec.entry.Values = []activity.Value{{
			Content: activityfeed.Content{
				Kind:  valueKind,
				Body:  body,
				Label: label,
			},
			From:         sender,
			To:           recipient,
			Owner:        sender,
			ReplySummary: textsanitize.MarkdownSource(decodeJSONString(fields["summary"])),
			ReplyDetails: textsanitize.MarkdownSource(decodeJSONString(fields["details"])),
		}}
		rec.entry.Values = append(rec.entry.Values, rec.projectSources(fields)...)
		activity.Identify(rec.entry.Values, rec.entry.Seq)
	case "reasoning":
		var summary []string
		_ = json.Unmarshal(fields["summary"], &summary)
		if len(summary) != 0 {
			rec.reasoningSummary = summary
		}
		refreshProjectedValues(rec)
		if complete {
			rec.reasoningSummary = nil
		}
	case "commandExecution":
		command := decodeJSONString(fields["command"])
		var display *struct {
			Script       string                     `json:"script"`
			Segments     []string                   `json:"segments"`
			StepKinds    []string                   `json:"stepKinds"`
			StepSubjects []*string                  `json:"stepSubjects"`
			StepDetails  []*directCommandStepDetail `json:"stepDetails"`
			EffectiveCwd string                     `json:"effectiveCwd"`
			SkillReads   []string                   `json:"skillReads"`
		}
		if raw := fields["display"]; len(raw) > 0 {
			_ = json.Unmarshal(raw, &display)
		}
		if display != nil {
			command = display.Script
		}
		status := decodeJSONString(fields["status"])
		cwd := decodeJSONString(fields["cwd"])
		agg := decodeJSONString(fields["aggregatedOutput"])
		if agg != "" {
			rec.output = agg
		}
		running := status == "inProgress"
		processID := decodeJSONString(fields["processId"])
		if processID != "" {
			rec.processID = processID
		}
		var startedAtMs int64
		if raw, ok := fields["startedAtMs"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &startedAtMs)
		}
		if running && processID != "" {
			if startedAtMs > 0 {
				rec.started = time.UnixMilli(startedAtMs)
			} else if rec.started.IsZero() {
				rec.started = c.nowTime()
			}
		}
		var exitCode *int
		if raw, ok := fields["exitCode"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &exitCode)
		}
		var durationMs int64
		if raw, ok := fields["durationMs"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &durationMs)
		}
		effectiveDir := cwd
		if display != nil && display.EffectiveCwd != "" {
			effectiveDir = display.EffectiveCwd
		}
		displayWorkdir := effectiveDir
		if filepath.Clean(displayWorkdir) == filepath.Clean(c.workspace) {
			displayWorkdir = ""
		}
		tail, tailOmitted := directCommandTail(rec.output)
		val := activity.Value{
			Content: activityfeed.Content{
				Kind:   "op",
				Verb:   "Run",
				Code:   command,
				Lang:   "bash",
				Fenced: strings.Contains(command, "\n"),
			},
			Workdir:     displayWorkdir,
			UserShell:   decodeJSONString(fields["source"]) == "userShell",
			ShowWorkdir: displayWorkdir != "",
			Running:     running,
			Exited:      exitCode != nil,
			Requested:   status == "declined",
			Failed:      status == "failed" || status == "declined",
			Duration:    time.Duration(durationMs) * time.Millisecond,
			Tail:        tail,
			TailOmitted: tailOmitted,
		}
		if running && !rec.started.IsZero() {
			val.Started = rec.started
		}
		if exitCode != nil {
			val.ExitCode = *exitCode
		}
		if complete && status == "completed" && exitCode != nil && *exitCode == 0 && display != nil && len(display.SkillReads) != 0 {
			if c.threadSkillReads == nil {
				c.threadSkillReads = make(map[string]activity.SkillSet)
			}
			c.threadSkillReads[threadID] = c.threadSkillReads[threadID].With(display.SkillReads...)
		}
		if status == "declined" {
			val.Approval = "Denied"
		}
		if rec.output != "" {
			val.Output = 1
			rec.advanceOutput()
		}
		var actions []binding.CommandAction
		if display == nil || len(display.StepKinds) == 0 {
			_ = json.Unmarshal(fields["commandActions"], &actions)
		}
		var segments, kinds []string
		if display != nil {
			segments, kinds = display.Segments, display.StepKinds
		} else if len(actions) > 1 {
			for _, action := range actions {
				segments = append(segments, action.Command)
				kinds = append(kinds, action.Type)
			}
		}
		pathBase := cmp.Or(effectiveDir, c.workspace)
		rec.entry.Values = nil
		if len(segments) < 2 {
			kind := ""
			if len(kinds) == 1 {
				kind = kinds[0]
			} else if len(actions) == 1 {
				kind = actions[0].Type
			}
			var subject *string
			if display != nil && len(display.StepSubjects) > 0 {
				subject = display.StepSubjects[0]
			}
			var detail *directCommandStepDetail
			if display != nil && len(display.StepDetails) > 0 {
				detail = display.StepDetails[0]
			}
			source := command
			if len(segments) == 1 {
				source = segments[0]
			}
			applyDirectCommandStep(&val, kind, source, command, pathBase, subject, detail)
			if status != "" && !running && exitCode != nil {
				if val.Verb == "Search" && directSearchOutputReliable(display != nil && len(display.Segments) == 1, command, source, effectiveDir != cwd) {
					if *exitCode == 0 || (detail != nil && detail.ExitOneIsNoMatch) {
						results := directSearchResultCount(rec.output, *exitCode)
						val.Results = &results
						if val.NoMatch() {
							val.Failed = false
						}
					}
				}
				if val.VCS() {
					if tool, worktree, staged, ok := activity.VCSIdentity(source, pathBase); ok {
						val.VCSTool, val.VCSWorktree, val.VCSStaged = tool, worktree, staged
					}
					if *exitCode == 0 && len(val.Changes) == 0 {
						val.Changes = activity.ParseVCSOutput(source, rec.output)
					}
				}
			}
		} else {
			for i, source := range segments {
				kind := ""
				if i < len(kinds) {
					kind = kinds[i]
				}
				var subject *string
				if display != nil && i < len(display.StepSubjects) {
					subject = display.StepSubjects[i]
				}
				var detail *directCommandStepDetail
				if display != nil && i < len(display.StepDetails) {
					detail = display.StepDetails[i]
				}
				step := activity.Value{
					Content:     activityfeed.Content{Kind: "op", Verb: "Run", Code: source, Lang: "bash", Fenced: strings.Contains(source, "\n")},
					Workdir:     val.Workdir,
					UserShell:   val.UserShell,
					ShowWorkdir: i == 0 && val.ShowWorkdir,
					Operation:   i + 2,
					Running:     running,
					Requested:   val.Requested,
				}
				applyDirectCommandStep(&step, kind, source, source, pathBase, subject, detail)
				if step.VCS() {
					if tool, worktree, staged, ok := activity.VCSIdentity(source, pathBase); ok {
						step.VCSTool, step.VCSWorktree, step.VCSStaged = tool, worktree, staged
					}
				}
				rec.entry.Values = append(rec.entry.Values, step)
			}
			val.BatchExit, val.Operation, val.Label, val.DetailCode, val.Code = true, 1, "combined output", command, ""
			val.ShowWorkdir = false
		}
		rec.entry.Values = append(rec.entry.Values, val)
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = status
		rec.entry.Live = running
		rec.entry.Running = running
		rec.entry.OutputComplete = status != "" && !running
		if running {
			rec.entry.Completed = time.Time{}
		} else if rec.entry.OutputComplete && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
	case "imageView":
		path := decodeJSONString(fields["path"])
		rec.entry.Values = []activity.Value{{
			Path:    path,
			Running: !complete,
			Exited:  complete,
			Content: activityfeed.Content{
				Kind: "op",
				Verb: "View",
			},
		}}
		if path != "" {
			rec.entry.Images = []string{path}
		}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
	case "projectSwitch", "titleChange":
		from := decodeJSONString(fields["from"])
		to := decodeJSONString(fields["to"])
		verb := "Project"
		if itemType == "titleChange" {
			verb = "Title"
			if from == "" {
				from = "None"
			}
		}
		label := ""
		switch {
		case from != "" && to != "":
			label = "`" + from + "` → `" + to + "`"
		case to != "":
			label = "`" + to + "`"
		case from != "":
			label = "`" + from + "`"
		}
		rec.entry.Values = []activity.Value{{
			Running: !complete,
			Exited:  complete,
			Content: activityfeed.Content{
				Kind:  "op",
				Verb:  verb,
				Label: label,
			},
		}}
		activity.Identify(rec.entry.Values, rec.entry.Seq)

	case "fileChange":
		var changeList []nativeFileChange
		_ = json.Unmarshal(fields["changes"], &changeList)
		status := decodeJSONString(fields["status"])
		running := status == "inProgress"
		exited := status != "" && !running
		vals := make([]activity.Value, 0, len(changeList))
		for _, ch := range changeList {
			verb, target := ch.Kind.operation(ch.Path)
			displayPath := pathdisplay.ForWorkspace(c.workspace, ch.Path)
			if verb == "Move" {
				displayPath += " => " + pathdisplay.ForWorkspace(c.workspace, ch.Kind.MovePath)
			}
			label := activity.SourceCode(displayPath)
			diff := ch.reviewFile()
			if status == "completed" {
				added, removed := diff.LineCounts()
				label += fmt.Sprintf(" +%d -%d", added, removed)
			}
			editOutcome := ""
			switch status {
			case "inProgress":
				editOutcome = "pending"
			case "failed", "declined":
				editOutcome = status
			}
			vals = append(vals, activity.Value{
				Path:        ch.Path,
				EditTarget:  target,
				Effect:      status != "completed",
				EditOutcome: editOutcome,
				Content: activityfeed.Content{
					Kind:   "op",
					Verb:   verb,
					Label:  label,
					Code:   diff.Diff,
					Lang:   "diff",
					Fenced: diff.Diff != "",
				},
				Running: running,
				Exited:  exited,
			})
			if status == "completed" {
				vals[len(vals)-1].EditAction = diff.Action()
			}
		}
		rec.entry.Values = vals
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = status
		rec.entry.OutputComplete = exited
		if exited && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
		if running && len(changeList) > 0 {
			c.setNativeFilePreviewLocked(threadID, rec.turnID, rec.id, changeList, false, false)
		} else if exited {
			if status == "declined" || len(changeList) == 0 {
				c.setNativeFilePreviewLocked(threadID, rec.turnID, rec.id, nil, false, false)
			} else if !c.completeNativePreviewLocked(threadID, rec.turnID, nativeFilePreviewID(threadID, rec.turnID, rec.id)) {
				c.setNativeFilePreviewLocked(threadID, rec.turnID, rec.id, nil, false, false)
			}
		}
	case "mcpToolCall":
		tool := decodeJSONString(fields["tool"])
		server := decodeJSONString(fields["server"])
		status := decodeJSONString(fields["status"])
		running := status == "inProgress"
		exited := status != "" && !running
		failed := status == "failed"
		label := tool
		if server != "" && tool != "" {
			label = server + "/" + tool
		}
		if label != "" {
			label = activity.SourceCode(label)
		}
		var durationMs int64
		if raw, ok := fields["durationMs"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &durationMs)
		}
		argsCode := formatDirectJSONField(fields["arguments"])
		output := formatDirectMCPOutput(fields["result"], fields["error"])
		if output != "" {
			rec.output = output
		}
		tail, tailOmitted := directCommandTail(rec.output)
		val := activity.Value{
			Content: activityfeed.Content{
				Kind:  "op",
				Verb:  "MCP",
				Label: label,
				Code:  argsCode,
			},
			Running:     running,
			Exited:      exited,
			Failed:      failed,
			Duration:    time.Duration(durationMs) * time.Millisecond,
			Tail:        tail,
			TailOmitted: tailOmitted,
		}
		if rec.output != "" {
			val.Output = 1
			rec.advanceOutput()
		}
		rec.entry.Values = []activity.Value{val}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = status
		rec.entry.Live = running
		rec.entry.Running = running
		rec.entry.OutputComplete = exited
		if exited && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
	case "dynamicToolCall":
		tool := decodeJSONString(fields["tool"])
		namespace := decodeJSONString(fields["namespace"])
		status := decodeJSONString(fields["status"])
		running := status == "inProgress"
		exited := status != "" && !running
		var success *bool
		if raw, ok := fields["success"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &success)
		}
		failed := status == "failed" || (success != nil && !*success)
		label := tool
		if namespace != "" && tool != "" {
			label = namespace + "/" + tool
		}
		if label != "" {
			label = activity.SourceCode(label)
		}
		var durationMs int64
		if raw, ok := fields["durationMs"]; ok && len(raw) > 0 {
			_ = json.Unmarshal(raw, &durationMs)
		}
		argsCode := formatDirectJSONField(fields["arguments"])
		output := formatDirectDynamicToolOutput(fields["contentItems"])
		if output != "" {
			rec.output = output
		}
		tail, tailOmitted := directCommandTail(rec.output)
		val := activity.Value{
			Content: activityfeed.Content{
				Kind:  "op",
				Verb:  "Tool",
				Label: label,
				Code:  argsCode,
			},
			Running:     running,
			Exited:      exited,
			Failed:      failed,
			Duration:    time.Duration(durationMs) * time.Millisecond,
			Tail:        tail,
			TailOmitted: tailOmitted,
		}
		if rec.output != "" {
			val.Output = 1
			rec.advanceOutput()
		}
		rec.entry.Values = []activity.Value{val}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = status
		rec.entry.Live = running
		rec.entry.Running = running
		rec.entry.OutputComplete = exited
		if exited && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
	case "collabAgentToolCall":
		c.projectCollabCallLocked(rec, raw, fields)
	case "webSearch":
		query := decodeJSONString(fields["query"])
		var action *struct {
			Type    string   `json:"type"`
			Query   string   `json:"query"`
			Queries []string `json:"queries"`
			URL     string   `json:"url"`
			Pattern string   `json:"pattern"`
		}
		if raw := fields["action"]; len(raw) > 0 && string(raw) != "null" {
			_ = json.Unmarshal(raw, &action)
		}
		label := formatDirectWebSearchLabel(query, action)
		val := activity.Value{
			Content: activityfeed.Content{
				Kind:  "op",
				Verb:  "Web Search",
				Label: label,
			},
			Running: !complete,
			Exited:  complete,
		}
		if complete {
			if raw := fields["results"]; len(raw) > 0 && string(raw) != "null" {
				var results []jsontext.Value
				if json.Unmarshal(raw, &results) == nil {
					count := len(results)
					val.Results = &count
				}
			}
		}
		rec.entry.Values = []activity.Value{val}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Live = !complete
		rec.entry.Running = !complete
		rec.entry.OutputComplete = complete
		if complete && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
	case "imageGeneration":
		status := decodeJSONString(fields["status"])
		revisedPrompt := decodeJSONString(fields["revisedPrompt"])
		savedPath := decodeJSONString(fields["savedPath"])
		var failure *struct {
			Message string `json:"message"`
		}
		if raw := fields["failure"]; len(raw) > 0 && string(raw) != "null" {
			_ = json.Unmarshal(raw, &failure)
		}
		failed := failure != nil || status == "failed"
		running := !complete && status != "completed" && !failed
		exited := complete || !running
		label := textsanitize.Safe(revisedPrompt, false)
		if label == "" && savedPath == "" {
			label = "image"
		}
		val := activity.Value{
			Content: activityfeed.Content{
				Kind:  "op",
				Verb:  "Generate",
				Label: label,
			},
			Path:    pathdisplay.ForWorkspace(c.workspace, savedPath),
			Running: running,
			Exited:  exited,
			Failed:  failed,
		}
		if failure != nil && failure.Message != "" {
			rec.output = failure.Message
			val.Tail, val.TailOmitted = directCommandTail(rec.output)
			val.Output = 1
			rec.advanceOutput()
		}
		rec.entry.Values = []activity.Value{val}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = status
		rec.entry.Live = running
		rec.entry.Running = running
		rec.entry.OutputComplete = exited
		if exited && rec.entry.Completed.IsZero() {
			rec.entry.Completed = time.Now()
		}
	case "subAgentActivity":
		c.projectSubAgentLocked(rec, fields)
	case "agentSideQuestion":
		c.projectAgentSideQuestionLocked(rec, fields)
	case "contextCompaction":
		c.projectCompactionLocked(rec, fields)
	case "contextResetOutcome":
		c.projectResetOutcomeLocked(rec, decodeJSONString(fields["status"]), decodeJSONString(fields["diagnostic"]))
	case "hookRun":
		var run directHookRun
		if json.Unmarshal(fields["run"], &run) == nil {
			rec.hookRunID = run.ID
			c.projectHookRunRecordLocked(rec, run, complete)
		}
	case "hookPrompt":
		var fragments []struct {
			Text      string `json:"text"`
			HookRunID string `json:"hookRunId"`
		}
		if json.Unmarshal(fields["fragments"], &fragments) == nil {
			run := hookPromptFallbackRun(fragments)
			rec.hookRunID = run.ID
			c.projectHookRunRecordLocked(rec, run, true)
		}
	default:
		// Render server-owned inline cards and future ThreadItem models directly
		// from their server-published fields without adding Go backend state.
		title := cmp.Or(
			decodeJSONString(fields["title"]),
			decodeJSONString(fields["header"]),
			decodeJSONString(fields["label"]),
			itemType,
		)
		body := cmp.Or(
			decodeJSONString(fields["body"]),
			decodeJSONString(fields["markdown"]),
			decodeJSONString(fields["text"]),
			decodeJSONString(fields["summary"]),
		)
		rec.entry.Text = body
		rec.entry.Values = []activity.Value{{
			Content: activityfeed.Content{
				Kind: "message",
				Verb: title,
				Body: body,
			},
		}}
		activity.Identify(rec.entry.Values, rec.entry.Seq)
		rec.entry.Outcome = decodeJSONString(fields["status"])
	}
	rec.entry.Revision++
	if (itemType == "commandExecution" || itemType == "fileChange") && complete && rec.entry.OutputComplete {
		key := nativeEditItem{rec.threadID, rec.turnID, rec.id}
		if _, known := c.editReceipts[key]; !known {
			c.queueReceiptLocked(key)
		}
	}
	if itemType == "commandExecution" {
		c.refreshCommandDetailsLocked(rec)
		if processID := decodeJSONString(fields["processId"]); rec.entry.OutputComplete && processID != "" {
			c.removeLiveProcessLocked(sessionpresentation.Process{Thread: threadID, Turn: turnID, Item: itemID, ID: processID})
		} else {
			c.updateProcessDetailsLocked()
		}
	} else if itemType == "fileChange" && c.detailApprovalLabelLocked(rec) != "" {
		c.refreshApprovalDetailsLocked(rec)
	}
	return itemType
}

func refreshProjectedValues(rec *directItemRecord) {
	var details *activity.ItemDetails
	if rec.entry.Kind == "reasoning" {
		rec.entry.Text = strings.Join(rec.reasoningSummary, "\n\n")
		if strings.TrimSpace(rec.entry.Text) == "" {
			rec.entry.Values = nil
			return
		}
		details = &activity.ItemDetails{ReasoningLive: rec.entry.Live}
	}
	rec.entry.Values = (activity.ItemContent{
		Facts: rec.entry.Facts, Details: details, ReasoningParts: rec.reasoningSummary,
	}).Values()
}

func extractUserMessageText(raw jsontext.Value) string {
	message, _ := extractUserMessage(raw)
	return message
}

type directUserMessagePart struct {
	Type     string                     `json:"type"`
	Text     string                     `json:"text"`
	Name     string                     `json:"name"`
	Elements []binding.InputTextElement `json:"text_elements"`
}

func extractUserMessage(raw jsontext.Value) (string, []activity.TextSpan) {
	var parts []directUserMessagePart
	if err := json.Unmarshal(raw, &parts); err != nil {
		return "", nil
	}
	return projectUserMessage(parts)
}

func projectUserMessage(parts []directUserMessagePart) (string, []activity.TextSpan) {
	var skillLabels map[string]bool
	var imagesRemaining int
	for _, part := range parts {
		if part.Type == "image" || part.Type == "localImage" {
			imagesRemaining++
		}
		if part.Type == "skill" && part.Name != "" {
			if skillLabels == nil {
				skillLabels = make(map[string]bool)
			}
			skillLabels["$"+part.Name] = true
		}
	}
	var message strings.Builder
	var spans []activity.TextSpan
	var imageIndex, markedImages int
	imageSpans := make(map[int]bool)
	var previousText bool
	for _, part := range parts {
		if part.Type == "image" || part.Type == "localImage" {
			imageIndex++
			imagesRemaining--
			// The browser sends its typed markers in text before the image parts.
			// The terminal sends only the image parts at their positions in text.
			if markedImages > 0 {
				markedImages--
				continue
			}
			if !previousText && message.Len() != 0 {
				message.WriteByte(' ')
			}
			start := message.Len()
			message.WriteString(fmt.Sprintf("[Image %d]", imageIndex))
			spans = append(spans, activity.TextSpan{Start: start, End: message.Len(), Kind: activity.ImageToken})
			previousText = false
			continue
		}
		if part.Text == "" {
			continue
		}
		if previousText {
			message.WriteByte('\n')
		}
		previousText = true
		offset := message.Len()
		message.WriteString(part.Text)
		for _, element := range part.Elements {
			start, end := element.ByteRange.Start, element.ByteRange.End
			if start < 0 || end <= start || end > len(part.Text) || part.Text[start:end] != element.Placeholder {
				continue
			}
			switch {
			case markedImages < imagesRemaining && !imageSpans[offset+start] &&
				strings.HasPrefix(element.Placeholder, "[Image ") && strings.HasSuffix(element.Placeholder, "]"):
				imageSpans[offset+start] = true
				markedImages++
				spans = append(spans, activity.TextSpan{Start: offset + start, End: offset + end, Kind: activity.ImageToken})
			case skillLabels[element.Placeholder]:
				spans = append(spans, activity.TextSpan{Start: offset + start, End: offset + end, Kind: activity.SkillToken})
			case strings.HasPrefix(element.Placeholder, "@"):
				spans = append(spans, activity.TextSpan{Start: offset + start, End: offset + end, Kind: activity.FileToken})
			}
		}
	}
	slices.SortFunc(spans, func(a, b activity.TextSpan) int { return cmp.Compare(a.Start, b.Start) })
	previousEnd := 0
	spans = slices.DeleteFunc(spans, func(span activity.TextSpan) bool {
		if span.Start < previousEnd {
			return true
		}
		previousEnd = span.End
		return false
	})
	return message.String(), spans
}

const spilledPreviewMaxRunes = 120

func summarizeSpilledUserMessage(parts []directUserMessagePart) (fullText, preview, meta string) {
	var textParts []string
	var previewParts []string
	for _, part := range parts {
		if part.Type != "text" || part.Text == "" {
			continue
		}
		textParts = append(textParts, part.Text)
		if !strings.HasPrefix(part.Text, "\n\n---\nUser selections:\n") {
			previewParts = append(previewParts, part.Text)
		}
	}
	fullText = strings.Join(textParts, "\n")
	if fullText == "" {
		return "", "", ""
	}
	previewSource := strings.Join(previewParts, " ")
	if previewSource == "" {
		previewSource = fullText
	}
	preview = truncateSpilledPreview(previewSource, spilledPreviewMaxRunes)
	meta = formatSpilledMeta(fullText)
	return fullText, preview, meta
}

func truncateSpilledPreview(raw string, maxRunes int) string {
	collapsed := strings.Join(strings.Fields(textsanitize.Safe(raw, true)), " ")
	if collapsed == "" {
		return ""
	}
	runes := []rune(collapsed)
	if len(runes) <= maxRunes {
		return collapsed
	}
	return strings.TrimRight(string(runes[:maxRunes]), " ") + "…"
}

func formatSpilledMeta(text string) string {
	byteCount := len(text)
	var sizeLabel string
	switch {
	case byteCount < 1024:
		sizeLabel = fmt.Sprintf("%d B", byteCount)
	case byteCount < 1024*1024:
		sizeLabel = fmt.Sprintf("%.1f KB", float64(byteCount)/1024)
	default:
		sizeLabel = fmt.Sprintf("%.1f MB", float64(byteCount)/(1024*1024))
	}
	trimmed := strings.TrimSuffix(text, "\n")
	lines := strings.Count(trimmed, "\n") + 1
	lineLabel := fmt.Sprintf("%d lines", lines)
	if lines == 1 {
		lineLabel = "1 line"
	}
	return sizeLabel + " · " + lineLabel
}

func projectSpilledUserMessage(spilledPath string, parts []directUserMessagePart) (string, []activity.TextSpan) {
	var skillLabels map[string]bool
	var imagesRemaining int
	for _, part := range parts {
		if part.Type == "image" || part.Type == "localImage" {
			imagesRemaining++
		}
		if part.Type == "skill" && part.Name != "" {
			if skillLabels == nil {
				skillLabels = make(map[string]bool)
			}
			skillLabels["$"+part.Name] = true
		}
	}

	var message strings.Builder
	var spans []activity.TextSpan
	emit := func(token string, kind activity.TokenKind) {
		if token == "" {
			return
		}
		if message.Len() > 0 {
			message.WriteByte(' ')
		}
		start := message.Len()
		message.WriteString(token)
		spans = append(spans, activity.TextSpan{Start: start, End: message.Len(), Kind: kind})
	}

	emit(attachments.FormatPathReference(spilledPath), activity.FileToken)

	emittedSkills := make(map[string]bool)
	var imageIndex, markedImages int
	for _, part := range parts {
		switch {
		case part.Type == "image" || part.Type == "localImage":
			imageIndex++
			imagesRemaining--
			if markedImages > 0 {
				markedImages--
				continue
			}
			emit(fmt.Sprintf("[Image %d]", imageIndex), activity.ImageToken)
		case part.Type == "skill" && part.Name != "":
			label := "$" + part.Name
			if !emittedSkills[label] {
				emittedSkills[label] = true
				emit(label, activity.SkillToken)
			}
		case part.Type == "mention" && part.Name != "":
			emit("@"+part.Name, activity.FileToken)
		case part.Text == "":
			continue
		case len(part.Elements) > 0:
			elements := slices.Clone(part.Elements)
			slices.SortFunc(elements, func(a, b binding.InputTextElement) int {
				return cmp.Compare(a.ByteRange.Start, b.ByteRange.Start)
			})
			prevEnd := 0
			for _, element := range elements {
				start, end := element.ByteRange.Start, element.ByteRange.End
				if start < prevEnd || end <= start || end > len(part.Text) || part.Text[start:end] != element.Placeholder {
					continue
				}
				prevEnd = end
				switch {
				case markedImages < imagesRemaining &&
					strings.HasPrefix(element.Placeholder, "[Image ") &&
					strings.HasSuffix(element.Placeholder, "]"):
					markedImages++
					emit(element.Placeholder, activity.ImageToken)
				case skillLabels[element.Placeholder] && !emittedSkills[element.Placeholder]:
					emittedSkills[element.Placeholder] = true
					emit(element.Placeholder, activity.SkillToken)
				case strings.HasPrefix(element.Placeholder, "@"):
					emit(element.Placeholder, activity.FileToken)
				}
			}
		default:
			if trimmed := strings.TrimSpace(part.Text); strings.HasPrefix(trimmed, "@") {
				if ref, err := attachments.ParseReference(trimmed); err == nil && ref.Path != "" {
					emit(trimmed, activity.FileToken)
				}
			}
		}
	}
	return message.String(), spans
}

func directCommandVerb(kind string) string {
	switch kind {
	case "read":
		return "Read"
	case "search":
		return "Search"
	case "list", "listFiles":
		return "List"
	case "inspect":
		return "Inspect"
	case "stage":
		return "Stage"
	case "commit":
		return "Commit"
	case "skill":
		return "Skill"
	default:
		return "Run"
	}
}

func decodeJSONString(raw jsontext.Value) string {
	if len(raw) == 0 {
		return ""
	}
	var s string
	if err := json.Unmarshal(raw, &s); err == nil {
		return s
	}
	return ""
}

type nativeFileChange struct {
	Path string          `json:"path"`
	Kind nativePatchKind `json:"kind"`
	Diff string          `json:"diff"`
}

type nativePatchKind struct {
	Type     string `json:"type"`
	MovePath string `json:"move_path"`
}

func (kind nativePatchKind) operation(path string) (verb, label string) {
	switch kind.Type {
	case "add":
		return "Create", path
	case "delete":
		return "Delete", path
	case "update":
		if kind.MovePath != "" {
			return "Move", path + " => " + kind.MovePath
		}
	}
	return "Edit", path
}

func (c *directNativeConnection) removeNativePreviewsLocked(match func(preview.Preview) bool) {
	if slices.ContainsFunc(c.live, match) {
		c.live = slices.DeleteFunc(c.live, match)
		c.liveDirty = true
	}
}

func nativeFilePreviewID(threadID, turnID, itemID string) string {
	return fmt.Sprintf("filechange:%q:%q:%s", threadID, turnID, itemID)
}

func (c *directNativeConnection) setNativeFilePreviewLocked(threadID, turnID, itemID string, updates []nativeFileChange, patchUpdate, complete bool) {
	id := nativeFilePreviewID(threadID, turnID, itemID)
	match := func(p preview.Preview) bool { return p.Thread == threadID && p.Turn == turnID && p.ID == id }
	if len(updates) == 0 {
		c.removeNativePreviewsLocked(match)
		return
	}
	files := make([]diffmodel.ReviewFile, 0, len(updates))
	for _, update := range updates {
		files = append(files, update.reviewFile())
	}
	status := "Editing"
	if complete {
		status = "Edited"
	}
	edit := preview.Preview{
		ID: id, Workspace: c.workspace, Caller: cmp.Or(c.threadCallers[threadID], "/root"),
		Turn: turnID, Thread: threadID, Files: files, PatchUpdate: patchUpdate,
		DiffText: true, Status: status, Complete: complete,
	}
	if index := slices.IndexFunc(c.live, match); index >= 0 {
		c.live[index] = edit
	} else {
		c.live = append(c.live, edit)
	}
	c.liveDirty = true
}

func (c *directNativeConnection) completeNativePreviewLocked(threadID, turnID, id string) bool {
	index := slices.IndexFunc(c.live, func(p preview.Preview) bool {
		return p.Thread == threadID && p.Turn == turnID && p.ID == id
	})
	if index < 0 {
		return false
	}
	c.live[index].Complete = true
	c.live[index].Status = "Edited"
	c.liveDirty = true
	return true
}

type directCommandReadTarget struct {
	Path   string   `json:"path"`
	Ranges []string `json:"ranges"`
}

type directCommandStepDetail struct {
	Type             string         `json:"type"`
	Targets          jsontext.Value `json:"targets"`
	Query            string         `json:"query"`
	NonFile          bool           `json:"nonFile"`
	ExitOneIsNoMatch bool           `json:"exitOneIsNoMatch"`
}

func applyDirectCommandStep(val *activity.Value, kind, source, fullCommand, workDir string, subject *string, detail *directCommandStepDetail) {
	verb := directCommandVerb(kind)
	val.Verb = verb
	if detail != nil {
		switch detail.Type {
		case "reads":
			var targets []directCommandReadTarget
			if json.Unmarshal(detail.Targets, &targets) == nil && len(targets) > 0 {
				nonFile := detail.NonFile || verb == "Skill"
				reads := make([]activityfeed.Read, 0, len(targets))
				for _, target := range targets {
					path := target.Path
					if verb != "Skill" && verb != "Inspect" {
						path = pathdisplay.ForWorkspace(workDir, path)
					} else if verb == "Inspect" && strings.ContainsAny(path, "/\\") {
						path = pathdisplay.ForWorkspace(workDir, path)
					}
					reads = append(reads, activityfeed.Read{
						Path:    path,
						Ranges:  slices.Clone(target.Ranges),
						NonFile: nonFile,
					})
				}
				val.Kind = "reads"
				val.Reads = reads
				val.SearchTargets = nil
				val.Label = ""
				val.DetailCode = fullCommand
				val.Code = ""
				val.Fenced = false
				return
			}
		case "search":
			var targets []string
			_ = json.Unmarshal(detail.Targets, &targets)
			if detail.Query != "" {
				searchTargets := make([]string, 0, len(targets))
				for _, target := range targets {
					searchTargets = append(searchTargets, pathdisplay.ForWorkspace(workDir, target))
				}
				val.Kind = "op"
				val.Verb = "Search"
				val.Label = directSearchLabel(detail.Query, targets, workDir)
				val.SearchTargets = searchTargets
				val.DetailCode = fullCommand
				val.Code = ""
				val.Fenced = false
				return
			}
		}
	}
	if kind == "" || kind == "run" || kind == "stage" || kind == "commit" {
		if projected := activity.Operations(activity.ShellSource(source, workDir)); len(projected) == 1 {
			p := projected[0]
			if (p.EditSource == "" || val.Running || val.Requested) &&
				(p.Kind == "reads" || p.VCS() || p.Verb != "Run" || p.Label != "" || len(p.Timeouts) > 0 || (p.Lang != "" && p.Lang != "bash")) {
				val.Content = p.Content
				if p.Kind == "reads" || p.Label != "" {
					val.DetailCode = fullCommand
				}
				return
			}
		}
	}
	if subject != nil && *subject != "" {
		val.Label, val.DetailCode, val.Code = activity.SourceCode(*subject), fullCommand, ""
		val.Fenced = false
		return
	}
	val.Code = source
	if val.Code != fullCommand {
		val.DetailCode = fullCommand
	}
	val.Fenced = strings.Contains(val.Code, "\n")
}

func isDirectOmittedCommand(fields map[string]jsontext.Value) bool {
	if raw := fields["display"]; len(raw) > 0 {
		var display struct {
			OmitFromTranscript bool `json:"omitFromTranscript"`
		}
		if json.Unmarshal(raw, &display) == nil {
			return display.OmitFromTranscript
		}
	}
	return false
}

// directSearchOutputReliable reports whether rec.output comes solely from the
// single displayed search step rather than combined output that may include
// stripped decorative echo/printf headings.
func directSearchOutputReliable(singleSegment bool, script, source string, hadEffectiveCwd bool) bool {
	if !singleSegment || script == source {
		return true
	}
	if !hadEffectiveCwd {
		return false
	}
	prefix := strings.TrimSuffix(script, source)
	return !strings.Contains(prefix, "echo") && !strings.Contains(prefix, "printf")
}

func directSearchLabel(query string, targets []string, workDir string) string {
	var out strings.Builder
	out.WriteString(activity.SourceCode(query))
	if len(targets) > 0 {
		out.WriteString(" in ")
		for i, target := range targets {
			if i > 0 {
				out.WriteByte(' ')
			}
			out.WriteString(activity.SourceCode(pathdisplay.ForWorkspace(workDir, target)))
		}
	}
	return out.String()
}

func directSearchResultCount(output string, exitCode int) int {
	if exitCode == 1 && strings.TrimSpace(output) == "" {
		return 0
	}
	count := 0
	for line := range strings.SplitSeq(output, "\n") {
		if strings.TrimSpace(line) != "" {
			count++
		}
	}
	return count
}

func formatDirectJSONField(raw jsontext.Value) string {
	trimmed := strings.TrimSpace(string(raw))
	if trimmed == "" || trimmed == "null" || trimmed == "{}" || trimmed == "[]" {
		return ""
	}
	var parsed any
	if err := json.Unmarshal(raw, &parsed); err != nil {
		return trimmed
	}
	formatted, err := json.Marshal(parsed, jsontext.WithIndent("  "))
	if err != nil {
		return trimmed
	}
	return string(formatted)
}

func formatDirectMCPOutput(resultRaw, errRaw jsontext.Value) string {
	var parts []string
	if len(errRaw) > 0 && string(errRaw) != "null" {
		var errObj struct {
			Message string `json:"message"`
		}
		if json.Unmarshal(errRaw, &errObj) == nil && errObj.Message != "" {
			parts = append(parts, errObj.Message)
		} else {
			parts = append(parts, strings.TrimSpace(string(errRaw)))
		}
	}
	if len(resultRaw) > 0 && string(resultRaw) != "null" {
		var res struct {
			Content []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"content"`
			StructuredContent jsontext.Value `json:"structuredContent"`
		}
		if json.Unmarshal(resultRaw, &res) == nil {
			for _, item := range res.Content {
				if item.Text != "" {
					parts = append(parts, item.Text)
				}
			}
			if len(parts) == 0 && len(res.StructuredContent) > 0 && string(res.StructuredContent) != "null" {
				if formatted := formatDirectJSONField(res.StructuredContent); formatted != "" {
					parts = append(parts, formatted)
				}
			}
		}
		if len(parts) == 0 {
			if formatted := formatDirectJSONField(resultRaw); formatted != "" {
				parts = append(parts, formatted)
			}
		}
	}
	return strings.Join(parts, "\n")
}

func formatDirectDynamicToolOutput(itemsRaw jsontext.Value) string {
	if len(itemsRaw) == 0 || string(itemsRaw) == "null" {
		return ""
	}
	var items []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if json.Unmarshal(itemsRaw, &items) != nil {
		return formatDirectJSONField(itemsRaw)
	}
	var parts []string
	for _, item := range items {
		if item.Text != "" {
			parts = append(parts, item.Text)
		}
	}
	return strings.Join(parts, "\n")
}

func formatDirectWebSearchLabel(query string, action *struct {
	Type    string   `json:"type"`
	Query   string   `json:"query"`
	Queries []string `json:"queries"`
	URL     string   `json:"url"`
	Pattern string   `json:"pattern"`
}) string {
	if action != nil {
		switch action.Type {
		case "search":
			var queries []string
			for _, q := range action.Queries {
				if trimmed := strings.TrimSpace(q); trimmed != "" {
					queries = append(queries, trimmed)
				}
			}
			if len(queries) > 0 {
				return activity.SourceCode(strings.Join(queries, " | "))
			}
			if q := strings.TrimSpace(cmp.Or(action.Query, query)); q != "" {
				return activity.SourceCode(q)
			}
		case "openPage":
			if target := strings.TrimSpace(cmp.Or(action.URL, query)); target != "" {
				return activity.SourceCode(target)
			}
		case "findInPage":
			pattern := strings.TrimSpace(action.Pattern)
			url := strings.TrimSpace(action.URL)
			switch {
			case pattern != "" && url != "":
				return activity.SourceCode(pattern) + " in " + activity.SourceCode(url)
			case pattern != "":
				return activity.SourceCode(pattern)
			case url != "":
				return activity.SourceCode(url)
			case strings.TrimSpace(query) != "":
				return activity.SourceCode(strings.TrimSpace(query))
			}
		default:
			if q := strings.TrimSpace(query); q != "" {
				return activity.SourceCode(q)
			}
		}
	} else if q := strings.TrimSpace(query); q != "" {
		return activity.SourceCode(q)
	}
	return ""
}

type directHookRun struct {
	ID            string `json:"id"`
	EventName     string `json:"eventName"`
	HandlerType   string `json:"handlerType"`
	ExecutionMode string `json:"executionMode"`
	SourcePath    string `json:"sourcePath"`
	Status        string `json:"status"`
	StatusMessage string `json:"statusMessage"`
	Command       string `json:"command"`
	StartedAt     int64  `json:"startedAt"`
	CompletedAt   *int64 `json:"completedAt"`
	DurationMs    *int64 `json:"durationMs"`
	Entries       []struct {
		Kind string `json:"kind"`
		Text string `json:"text"`
	} `json:"entries"`
}

func hookPromptFallbackRun(fragments []struct {
	Text      string `json:"text"`
	HookRunID string `json:"hookRunId"`
}) directHookRun {
	run := directHookRun{
		EventName:     "Stop",
		HandlerType:   "command",
		ExecutionMode: "sync",
		Status:        "blocked",
	}
	if len(fragments) > 0 {
		run.ID = fragments[0].HookRunID
		if eventKebab, rest, ok := strings.Cut(fragments[0].HookRunID, ":"); ok {
			switch eventKebab {
			case "stop":
				run.EventName = "Stop"
			case "subagent-stop":
				run.EventName = "SubagentStop"
			}
			if _, sourcePath, ok := strings.Cut(rest, ":"); ok {
				run.SourcePath = sourcePath
			}
		}
	}
	for _, fragment := range fragments {
		text := strings.TrimSpace(fragment.Text)
		if text == "" {
			continue
		}
		run.Entries = append(run.Entries, struct {
			Kind string `json:"kind"`
			Text string `json:"text"`
		}{Kind: "feedback", Text: text})
	}
	return run
}

func (c *directNativeConnection) upsertHookRunLocked(threadID, turnID string, run directHookRun, completed bool) {
	var rec *directItemRecord
	if completed {
		records := c.items[threadID]
		for i := len(records) - 1; i >= 0; i-- {
			candidate := records[i]
			if candidate.itemType == "hook" && candidate.hookRunID == run.ID && candidate.entry.Running &&
				(turnID == "" || candidate.turnID == "" || candidate.turnID == turnID) {
				rec = candidate
				break
			}
		}
	}
	if rec == nil {
		itemID := "hook:" + run.ID
		if c.itemsByID[directItemKey{threadID, itemID}] != nil {
			c.nextHookSeq++
			itemID = fmt.Sprintf("hook:%s#%d", run.ID, c.nextHookSeq)
		}
		rec = c.ensureItemLocked(threadID, turnID, itemID, "hook", "hook")
		rec.hookRunID = run.ID
	}
	c.projectHookRunRecordLocked(rec, run, completed)
	rec.entry.Revision++
}

func (c *directNativeConnection) projectHookRunRecordLocked(rec *directItemRecord, run directHookRun, completed bool) {
	status := cmp.Or(run.Status, "running")
	if !completed && status == "" {
		status = "running"
	}
	running := !completed && status == "running"
	hasError := status == "failed" || status == "blocked"
	var lines []string
	for _, entry := range run.Entries {
		if entry.Kind == "error" {
			hasError = true
		}
		text := strings.TrimSpace(entry.Text)
		if text == "" {
			continue
		}
		if entry.Kind != "" {
			lines = append(lines, entry.Kind+": "+text)
		} else {
			lines = append(lines, text)
		}
	}
	if msg := strings.TrimSpace(run.StatusMessage); msg != "" {
		lines = append(lines, msg)
	}
	rec.output = strings.Join(lines, "\n")
	tail, tailOmitted := directCommandTail(rec.output)
	var labelParts []string
	if run.EventName != "" {
		labelParts = append(labelParts, run.EventName)
	}
	target := strings.TrimSpace(run.Command)
	if target == "" {
		target = run.SourcePath
	}
	if target != "" {
		if strings.ContainsAny(target, "\r\n") {
			target = strings.Join(strings.Fields(target), " ")
		}
		labelParts = append(labelParts, activity.SourceCode(pathdisplay.ForWorkspace(c.workspace, target)))
	}
	if run.ExecutionMode != "" {
		labelParts = append(labelParts, run.ExecutionMode)
	}
	var started time.Time
	if run.StartedAt > 0 {
		started = time.Unix(run.StartedAt, 0)
	}
	var duration time.Duration
	if run.DurationMs != nil && *run.DurationMs > 0 {
		duration = time.Duration(*run.DurationMs) * time.Millisecond
	}
	val := activity.Value{
		Content: activityfeed.Content{
			Kind:  "op",
			Verb:  "Run",
			Label: strings.Join(labelParts, " · "),
		},
		Hook: &activity.HookDetails{
			HandlerType:   run.HandlerType,
			ExecutionMode: run.ExecutionMode,
			Status:        status,
			HasError:      hasError,
		},
		Running:     running,
		Exited:      completed || !running,
		Failed:      status == "failed" || status == "blocked" || hasError,
		Started:     started,
		Duration:    duration,
		Tail:        tail,
		TailOmitted: tailOmitted,
	}
	if rec.output != "" {
		val.Output = 1
		rec.advanceOutput()
	}
	rec.entry.Kind = "hook"
	rec.entry.Values = []activity.Value{val}
	activity.Identify(rec.entry.Values, rec.entry.Seq)
	rec.entry.Outcome = status
	rec.entry.Live = running
	rec.entry.Running = running
	rec.entry.ItemComplete = completed
	rec.entry.OutputComplete = completed || !running
	if completed && rec.entry.Completed.IsZero() {
		rec.entry.Completed = time.Now()
	}
}

func (change nativeFileChange) reviewFile() diffmodel.ReviewFile {
	file := diffmodel.ReviewFile{
		BeforePath: change.Path,
		AfterPath:  cmp.Or(change.Kind.MovePath, change.Path),
		Diff:       change.Diff,
	}
	switch change.Kind.Type {
	case "add":
		file.BeforePath = ""
		file.Diff = nativePreviewWholeFileDiff(file.Diff, '+')
	case "delete":
		file.AfterPath = ""
		file.Diff = nativePreviewWholeFileDiff(file.Diff, '-')
	}
	return file
}

// Native adds and deletes carry raw file content, not a unified patch.
func nativePreviewWholeFileDiff(content string, kind byte) string {
	if content == "" {
		return ""
	}
	rows := strings.Count(content, "\n")
	terminated := strings.HasSuffix(content, "\n")
	if !terminated {
		rows++
	}
	var diff strings.Builder
	if kind == '+' {
		fmt.Fprintf(&diff, "@@ -0,0 +1,%d @@\n", rows)
	} else {
		fmt.Fprintf(&diff, "@@ -1,%d +0,0 @@\n", rows)
	}
	for line := range strings.SplitAfterSeq(content, "\n") {
		if line != "" {
			diff.WriteByte(kind)
			diff.WriteString(line)
		}
	}
	if !terminated {
		diff.WriteString("\n\\ No newline at end of file\n")
	}
	return diff.String()
}

func (c *directNativeConnection) observeThreadSkillsLocked(threadID string, names []string) {
	if threadID == "" || len(names) == 0 {
		return
	}
	if c.threadSkills == nil {
		c.threadSkills = make(map[string]activity.SkillSet)
	}
	c.threadSkills[threadID] = c.threadSkills[threadID].With(names...)
}

func (c *directNativeConnection) loadedSkillsLocked(threadID string) activity.SkillSet {
	return slices.Clone(c.threadSkills[threadID]).With(c.threadSkillReads[threadID]...)
}

func (c *directNativeConnection) refreshSubtree(ctx context.Context, rootThread string) {
	var resp struct {
		Data []directWireThread `json:"data"`
	}
	if err := c.wire.Call(ctx, "thread/subtree/list", map[string]any{"threadId": rootThread}, &resp); err != nil {
		return
	}
	c.mu.Lock()
	if c.mainThread != rootThread {
		c.mu.Unlock()
		return
	}
	var threads []string
	var roster []activity.AgentRow
	for i, th := range resp.Data {
		if _, found := c.threadUsage[th.ID]; !found {
			c.applyThreadUsageLocked(th.ID, th.TokenUsage)
		}
		c.observeThreadSkillsLocked(th.ID, th.Extra.Skills)
		threads = append(threads, th.ID)
		var name string
		if th.ID == rootThread {
			name = "/root"
		} else {
			parentID := cmp.Or(th.ParentThreadID, rootThread)
			name = (binding.ThreadInfo{ParentThreadID: parentID, Source: th.Source}).AgentPath()
			if name == "" && th.AgentNickname != "" {
				name = "/root/" + th.AgentNickname
			}
			if name == "" {
				name = fmt.Sprintf("/root/agent-%d", i)
			}
		}
		c.threadCallers[th.ID] = name
		depth := strings.Count(strings.TrimPrefix(name, "/"), "/")
		if th.ID == rootThread {
			depth = 0
		}
		var statusObj struct {
			Type        string   `json:"type"`
			ActiveFlags []string `json:"activeFlags"`
		}
		_ = json.Unmarshal(th.Status, &statusObj)
		agentState := (binding.ThreadInfo{AgentStatus: th.AgentStatus}).AgentState()
		loaded := ((statusObj.Type != "" && statusObj.Type != "notLoaded") || (statusObj.Type == "" && agentState == "running")) && agentState != "shutdown"
		c.observeThreadMetaLocked(th.ID, th, "", "", "", "", false)
		meta := c.threadMeta[th.ID]
		if !meta.activityLive {
			meta.activity = th.Extra.Activity
		}
		meta.loaded = loaded
		c.threadMeta[th.ID] = meta
		if th.ID == c.displayedThread && th.ID != rootThread && th.ID != c.sideThread && loaded && !c.subscribedChildren[th.ID] {
			c.signalDisplayLocked()
		}
		paused := agentState == "interrupted"
		waiting := statusObj.Type == "active" &&
			(slices.Contains(statusObj.ActiveFlags, "waitingOnApproval") ||
				slices.Contains(statusObj.ActiveFlags, "waitingOnUserInput"))
		responding := agentState == "running" || agentState == "" && statusObj.Type == "active"
		final := agentState == "completed" && th.ID != rootThread
		latestKind := ""
		if agentState == "errored" || agentState == "" && statusObj.Type == "systemError" {
			latestKind = "error"
		}
		facts := activity.AgentFacts{
			Name:       name,
			Role:       th.AgentRole,
			Thread:     th.ID,
			Responding: responding,
			Waiting:    waiting,
			Paused:     paused,
			Final:      final,
		}
		roster = append(roster, activity.AgentRow{
			Agent: activity.Agent{
				Status:     facts.ObservedStatus(latestKind),
				LatestKind: latestKind,
				AgentFacts: facts,
			},
			Depth: depth,
		})
	}
	processScopeChanged := c.family == nil || !slices.Equal(c.family.Threads, threads)
	c.family = &sessionapi.Family{
		Root:    rootThread,
		Threads: threads,
		Agents:  &activity.Publication{Roster: roster},
		Status:  sessionpresentation.Label{Text: c.statusTextLocked(), Running: c.busy},
	}
	c.publishLocked()
	c.mu.Unlock()
	if processScopeChanged {
		_ = c.refreshProcesses(ctx, rootThread)
	}
}

type directRateLimitWindow struct {
	Used    float64 `json:"usedPercent"`
	Minutes *int64  `json:"windowDurationMins"`
	Resets  *int64  `json:"resetsAt"`
}

func (w directRateLimitWindow) label(position int) string {
	if w.Minutes == nil {
		return []string{"primary", "secondary"}[position]
	}
	switch minutes := *w.Minutes; {
	case minutes == 10080:
		return "weekly"
	case minutes > 0 && minutes%60 == 0:
		return fmt.Sprintf("%dh", minutes/60)
	default:
		return fmt.Sprintf("%dm", minutes)
	}
}

type directRateLimitSnapshot struct {
	ID        *string                `json:"limitId"`
	Name      string                 `json:"limitName"`
	Primary   *directRateLimitWindow `json:"primary"`
	Secondary *directRateLimitWindow `json:"secondary"`
	Credits   *struct {
		Unlimited bool    `json:"unlimited"`
		Balance   *string `json:"balance"`
	} `json:"credits"`
}

func directObserveRateLimitSnapshot(windows *[2]*sessionpresentation.CaptionLimit, snapshot directRateLimitSnapshot) {
	if windows == nil {
		return
	}
	for i, w := range []*directRateLimitWindow{snapshot.Primary, snapshot.Secondary} {
		if w != nil {
			windows[i] = &sessionpresentation.CaptionLimit{
				Label: w.label(i),
				Used:  max(0, min(100, w.Used)),
			}
		}
	}
}

func directCaptionLimits(windows *[2]*sessionpresentation.CaptionLimit) []sessionpresentation.CaptionLimit {
	if windows == nil {
		return nil
	}
	var limits []sessionpresentation.CaptionLimit
	for _, w := range windows {
		if w != nil {
			limits = append(limits, *w)
		}
	}
	return limits
}

type directRateLimitsResponse struct {
	RateLimits directRateLimitSnapshot            `json:"rateLimits"`
	ByID       map[string]directRateLimitSnapshot `json:"rateLimitsByLimitId"`
	Resets     *struct {
		Available int64 `json:"availableCount"`
		Credits   []struct {
			Type    string `json:"resetType"`
			Status  string `json:"status"`
			Expires *int64 `json:"expiresAt"`
			Title   string `json:"title"`
		} `json:"credits"`
	} `json:"rateLimitResetCredits"`
}

func (c *directNativeConnection) refreshRateLimits(ctx context.Context, threadID string) error {
	if c.wire == nil || threadID == "" {
		return nil
	}
	params := map[string]string{"threadId": threadID}
	var resp directRateLimitsResponse
	if err := c.wire.Call(ctx, "account/rateLimits/read", params, &resp); err != nil {
		return err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.mainThread != threadID {
		return nil
	}
	c.cachedRateLimits = &resp
	c.cachedLimitsErr = ""
	if codex, ok := resp.ByID["codex"]; ok {
		directObserveRateLimitSnapshot(c.rateLimits, codex)
	} else {
		directObserveRateLimitSnapshot(c.rateLimits, resp.RateLimits)
	}
	if c.panel != nil && c.panelKind == "status" {
		c.updateOpenStatusPanelLocked(c.panel.ID)
	} else {
		c.publishLocked()
	}
	return nil
}

func (c *directNativeConnection) reloadThreadTranscript(ctx context.Context, threadID string) {
	c.reloadThreadTranscriptIfCurrent(ctx, threadID, 0)
}

func (c *directNativeConnection) reloadThreadTranscriptIfCurrent(ctx context.Context, threadID string, gen uint64) {
	c.mu.Lock()
	waitingForFirstInput := len(c.items[threadID]) == 0 || c.firstInputs[threadID].clientID != ""
	before := c.threadMeta[threadID].childTurn
	c.mu.Unlock()
	var resp struct {
		Thread directWireThread `json:"thread"`
	}
	if err := c.wire.Call(ctx, "thread/read", map[string]any{"threadId": threadID, "includeTurns": true}, &resp); err != nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	c.observeThreadMetaLocked(threadID, resp.Thread, "", "", "", "", false)
	records := c.items[threadID]
	preserveFirstInput := waitingForFirstInput && len(records) > 0 &&
		(threadID == c.mainThread || threadID == c.sideThread) && records[0].entry.Kind == "user"
	if _, hasUsage := c.threadUsage[threadID]; !preserveFirstInput || !hasUsage {
		c.applyThreadUsageLocked(threadID, resp.Thread.TokenUsage)
	}
	c.observeThreadSkillsLocked(threadID, resp.Thread.Extra.Skills)
	if gen != 0 && (c.displayGen != gen || c.displayedThread != threadID) {
		return
	}
	if preserveFirstInput {
		// The first canonical user item arrived during this read. Do not replace
		// the live initial transcript with a snapshot that may predate it.
		c.publishLocked()
		return
	}
	turns := resp.Thread.Turns
	if threadID == c.sideThread {
		first := slices.IndexFunc(turns, func(turn directWireTurn) bool { return turn.ID == c.sideFirstTurn })
		if c.sideFirstTurn == "" || first < 0 {
			return
		}
		turns = turns[first:]
	}
	c.hydrateThreadTurnsLocked(threadID, turns)
	if threadID != c.mainThread && threadID != c.sideThread && threadID != c.btwThread {
		c.restoreChildTurnLocked(threadID, resp.Thread, before)
	}
	c.publishLocked()
}

type directResumePage struct {
	Data       []directWireThread `json:"data"`
	NextCursor string             `json:"nextCursor"`
}

func resumeThreadLabel(th directWireThread) string {
	return cmp.Or(strings.TrimSpace(th.Name), strings.TrimSpace(th.Preview))
}

func (c *directNativeConnection) openResumePicker(ctx context.Context) error {
	c.mu.Lock()
	previous := c.resumeView
	view := sessionpresentation.ResumeView{Workspace: c.workspace, Startup: c.mainThread == ""}
	c.mu.Unlock()
	return c.loadResumeList(ctx, previous, view)
}

func (c *directNativeConnection) loadResumeList(ctx context.Context, previous *sessionpresentation.ResumeView, view sessionpresentation.ResumeView) error {
	params := map[string]any{
		"limit": 50, "modelProviders": []string{}, "archived": view.Archived,
		"currentAccountOnly": true, "sortKey": "updated_at",
	}
	cursor := view.PageAfter
	if cursor != "" {
		params["cursor"] = cursor
	}
	if !view.All && view.Workspace != "" {
		params["cwd"] = view.Workspace
	}
	var resp directResumePage
	if err := c.wire.Call(ctx, "thread/list", params, &resp); err != nil {
		return c.reportResumeError(previous, fmt.Errorf("list native threads: %w", err), cursor != "")
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.resumeView != previous {
		return nil
	}
	if view.ID == 0 {
		view.ID = c.revision + 1
	}
	view.Rows = slices.Clone(view.Rows)
	for _, th := range resp.Data {
		if th.ID == "" || th.ThreadSource == "mekugi_side" {
			continue
		}
		title, preview := resumeThreadLabel(th), strings.TrimSpace(th.Preview)
		if title == preview {
			preview = ""
		}
		view.Rows = append(view.Rows, sessionpresentation.ResumeRow{
			ID:        th.ID,
			Title:     title,
			Preview:   preview,
			Workspace: th.Cwd,
			Updated:   th.UpdatedAt,
			Branch:    th.GitInfo.Branch,
		})
	}
	view.PageAfter, view.Problem = resp.NextCursor, ""
	if cursor == "" {
		view.LoadedAt = time.Now()
	}
	c.resumeView = &view
	c.publishLocked()
	return nil
}

func (c *directNativeConnection) reportResumeError(view *sessionpresentation.ResumeView, err error, stopPaging bool) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if view != nil && c.resumeView == view {
		next := *view
		next.Problem = err.Error()
		if stopPaging {
			next.PageAfter = ""
		}
		c.resumeView = &next
		c.publishLocked()
	}
	return err
}

func (c *directNativeConnection) setFeedbackLocked(text string, alert bool) {
	c.feedbackText = text
	c.feedbackAlert = alert
	c.feedbackRev++
}
