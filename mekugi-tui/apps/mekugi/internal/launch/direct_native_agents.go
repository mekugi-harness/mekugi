package launch

import (
	"cmp"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activityfeed "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func (c *directNativeConnection) agentEndpointLocked(threadID string) string {
	if threadID == c.mainThread {
		return cmp.Or(c.threadCallers[threadID], "/root")
	}
	return cmp.Or(c.threadCallers[threadID], threadID)
}

func (c *directNativeConnection) projectSubAgentLocked(rec *directItemRecord, fields map[string]jsontext.Value) {
	target := decodeJSONString(fields["agentPath"])
	from := c.agentEndpointLocked(rec.threadID)
	switch decodeJSONString(fields["kind"]) {
	case "started":
		label := directAgentModel(fields)
		projectAgentTraffic(rec, "start", from, target, decodeJSONString(fields["assignment"]), label)
	case "interacted":
		// Old items do not record the operation or its body. Don't present
		// them as empty mail or assume that they were a new assignment.
		projectAgentTraffic(rec, "reply", from, target, "", "contacted")
	case "interrupted":
		projectAgentTraffic(rec, "interrupted", from, target, "", "interrupt requested")
	case "completed":
		projectAgentTraffic(rec, "final", target, from, "", "finished · reply pending")
		rec.entry.Agent = target
	}
}

type agentReplyKey struct{ turn, agent string }

type agentCompletionPosition struct {
	index    int
	appended bool
}

type agentReplyProjection struct {
	pending     map[agentReplyKey]string
	completions map[string]agentCompletionPosition
}

// A delivered reply replaces its provisional status during the publication
// pass. Legacy mail can pair only with an earlier marker for its agent and turn.
func (p *agentReplyProjection) correlate(rec *directItemRecord, entries []activity.Entry, entry *activity.Entry) {
	if entry.Kind != "final" || entry.Outcome != "" {
		return
	}
	key := agentReplyKey{rec.turnID, entry.Agent}
	switch rec.itemType {
	case "subAgentActivity":
		if p.pending == nil {
			p.pending = make(map[agentReplyKey]string)
		}
		p.pending[key] = rec.id
		if p.completions == nil {
			p.completions = make(map[string]agentCompletionPosition)
		}
		if position, ok := p.completions[rec.id]; ok && !position.appended {
			entry.Suppressed = true
		}
		p.completions[rec.id] = agentCompletionPosition{index: len(entries), appended: true}
	case "agentMail":
		id := cmp.Or(rec.completionActivityID, p.pending[key])
		delete(p.pending, key)
		if id == "" {
			return
		}
		if position := p.completions[id]; position.appended {
			entries[position.index].Suppressed = true
			return
		}
		if p.completions == nil {
			p.completions = make(map[string]agentCompletionPosition)
		}
		// An explicitly identified reply may be retained before its marker.
		p.completions[id] = agentCompletionPosition{}
	}
}

func directAgentModel(fields map[string]jsontext.Value) string {
	model, effort := decodeJSONString(fields["model"]), decodeJSONString(fields["reasoningEffort"])
	if model != "" && effort != "" {
		return model + " · " + effort
	}
	return cmp.Or(model, effort)
}

func projectAgentTraffic(rec *directItemRecord, kind, from, to, body, label string) {
	rec.entry.Kind, rec.entry.Agent, rec.entry.Text = kind, cmp.Or(to, from, rec.entry.Agent), body
	valueKind := kind
	if kind == "assignment" || kind == "reply" {
		valueKind = "message"
	}
	if kind == "start" || kind == "assignment" {
		rec.entry.Assignment = body != ""
		rec.entry.AssignmentTo, rec.entry.AssignmentText = to, body
	}
	rec.entry.Values = []activity.Value{{
		Content: activityfeed.Content{
			Kind: valueKind, Body: textsanitize.MarkdownSource(body), Label: textsanitize.Safe(label, false),
		},
		From: from, To: to, Owner: from,
	}}
	activity.Identify(rec.entry.Values, rec.entry.Seq)
}

func (c *directNativeConnection) projectAgentSideQuestionLocked(rec *directItemRecord, fields map[string]jsontext.Value) {
	rec.entry.Text = "Asked a side question"
	rec.entry.Values = (activity.ItemContent{
		Facts: rec.entry.Facts,
		SideQuestion: &activity.SideQuestion{
			From: c.agentEndpointLocked(rec.threadID), To: decodeJSONString(fields["target"]),
			Question: decodeJSONString(fields["question"]), Answer: decodeJSONString(fields["answer"]),
			Answered: rec.entry.ItemComplete,
		},
	}).Values()
}

// Keep only the current turn's waits in the live timing and roster index.
type directAgentWaitTurn struct {
	id          string
	records     []*directItemRecord
	elapsed     time.Duration
	timing      sessionpresentation.WaitTiming
	timingFloor time.Time
	timingValid bool
}

type directCollabObservation struct {
	AgentNames []string `json:"agentNames"`
	Wait       *struct {
		Mode           string   `json:"mode"`
		WakeReason     string   `json:"wakeReason"`
		ReadyThreadIDs []string `json:"readyThreadIds"`
	} `json:"wait"`
}

func (c *directNativeConnection) projectCollabCallLocked(rec *directItemRecord, raw jsontext.Value, fields map[string]jsontext.Value) {
	var call struct {
		Sender      string                   `json:"senderThreadId"`
		Receivers   []string                 `json:"receiverThreadIds"`
		Observation *directCollabObservation `json:"observation"`
		States      map[string]struct {
			Status  string `json:"status"`
			Message string `json:"message"`
		} `json:"agentsStates"`
	}
	_ = json.Unmarshal(raw, &call)
	from := c.agentEndpointLocked(cmp.Or(call.Sender, rec.threadID))
	tool, status := decodeJSONString(fields["tool"]), decodeJSONString(fields["status"])
	body := decodeJSONString(fields["prompt"])
	var names []string
	if call.Observation != nil {
		names = call.Observation.AgentNames
	}
	var to string
	if len(names) > 0 {
		to = names[0]
	}
	if len(call.Receivers) > 0 && (to == "" || to == call.Receivers[0]) {
		to = c.agentEndpointLocked(call.Receivers[0])
	}
	rec.entry.Outcome = status
	if tool == "wait" {
		var targets []activity.WaitTarget
		var replies []string
		legacy := call.Observation == nil || call.Observation.Wait == nil
		for i, id := range call.Receivers {
			name := c.agentEndpointLocked(id)
			if i < len(names) && names[i] != "" && names[i] != id {
				name = names[i]
			}
			state := call.States[id]
			disposition := state.Status
			if !legacy &&
				slices.Contains(call.Observation.Wait.ReadyThreadIDs, id) {
				if disposition == "" || disposition == "running" || disposition == "pendingInit" {
					disposition = "result ready"
				}
			}
			switch disposition {
			case "pendingInit":
				disposition = "starting"
			case "notFound":
				disposition = "not found"
			case "errored":
				disposition = "failed"
			}
			targets = append(targets, activity.WaitTarget{Name: name, Status: disposition})
			if legacy && strings.TrimSpace(state.Message) != "" {
				replies = append(replies, "### "+pathdisplay.AgentDisplayName(name)+"\n\n"+state.Message)
			}
		}
		previousStart, previousEnd := rec.waitStarted, rec.waitCompleted
		projectAgentWait(rec, fields, status, call.Observation, targets, replies)
		if rec.waitStarted.IsZero() || (previousStart.Equal(rec.waitStarted) && previousEnd.Equal(rec.waitCompleted)) {
			return
		}
		turn := c.agentWaits[rec.threadID]
		if turn.id != rec.turnID {
			if !previousStart.IsZero() {
				return
			}
			turn = directAgentWaitTurn{id: rec.turnID}
		}
		if c.agentWaits == nil {
			c.agentWaits = make(map[string]directAgentWaitTurn)
		}
		if previousStart.IsZero() {
			turn.records = append(turn.records, rec)
		}
		turn.timingValid = false
		c.agentWaits[rec.threadID] = turn
		return
	}
	if status == "interrupted" {
		projectAgentTraffic(rec, "interrupted", from, to, "", "interrupted")
		return
	}
	if status == "failed" {
		label := map[string]string{
			"spawnAgent": "start", "interruptAgent": "interrupt", "sendInput": "send input to",
			"resumeAgent": "resume", "closeAgent": "close",
		}[tool]
		diagnostic := "Agent operation failed."
		if label != "" {
			diagnostic = "Could not " + label + " agent."
		}
		projectAgentTraffic(rec, "error", from, to, diagnostic, "")
		return
	}
	switch tool {
	case "spawnAgent":
		if to == "" {
			projectCollabProgress(rec, "Starting agent")
		} else {
			projectAgentTraffic(rec, "start", from, to, body, directAgentModel(fields))
		}
	case "resumeAgent":
		projectAgentTraffic(rec, "reply", from, to, "", "resumed")
	case "closeAgent":
		projectAgentTraffic(rec, "interrupted", from, to, "", "closed")
	case "interruptAgent":
		projectAgentTraffic(rec, "interrupted", from, to, "", "interrupt requested")
	case "sendInput", "sendMessage":
		projectAgentTraffic(rec, "reply", from, to, body, "messaged")
	case "followupTask":
		projectAgentTraffic(rec, "assignment", from, to, body, "")
	case "listAgents":
		if call.Observation != nil {
			unit := "agents"
			if len(names) == 1 {
				unit = "agent"
			}
			projectCollabProgress(rec, fmt.Sprintf("Listed %d %s", len(names), unit))
		} else {
			projectCollabProgress(rec, "Listed agents")
		}
	case "inspectAgent":
		projectCollabProgress(rec, "Inspected "+pathdisplay.AgentDisplayName(to))
	default:
		projectCollabProgress(rec, "Agent operation "+tool)
	}
}

func projectCollabProgress(rec *directItemRecord, label string) {
	rec.entry.Kind, rec.entry.Text = "progress", label
	refreshProjectedValues(rec)
}

func nativeItemTime(fields map[string]jsontext.Value, name string) time.Time {
	var ms int64
	if json.Unmarshal(fields[name], &ms) == nil && ms > 0 {
		return time.UnixMilli(ms)
	}
	return time.Time{}
}

func projectAgentWait(
	rec *directItemRecord, fields map[string]jsontext.Value, status string, observation *directCollabObservation,
	targets []activity.WaitTarget, replies []string,
) {
	active := status == "inProgress"
	rec.waitStarted = cmp.Or(nativeItemTime(fields, "startedAtMs"), rec.waitStarted)
	if active && rec.waitStarted.IsZero() {
		rec.waitStarted = rec.entry.Observed
	}
	if !active {
		rec.waitCompleted = cmp.Or(nativeItemTime(fields, "completedAtMs"), rec.entry.Completed)
	}
	rec.entry.Kind, rec.entry.Live, rec.entry.Running = "progress", active, active
	label, reason := "Finished waiting", ""
	if active {
		label = "Waiting"
	}
	if len(targets) > 0 {
		label += " for"
	} else {
		label += " for agent activity"
	}
	if observation != nil && observation.Wait != nil {
		mode := observation.Wait.Mode
		if len(targets) > 0 && (mode == "any" || mode == "all") {
			label += " " + mode + " of"
		}
		switch observation.Wait.WakeReason {
		case "agentsReady":
			reason = "agent results ready"
		case "message":
			reason = "message received"
		case "progress":
			reason = "progress available"
		}
	}
	if status == "interrupted" || status == "failed" {
		reason = status
	}
	rec.entry.Text = label
	content := activityfeed.Content{Kind: "progress", Body: label}
	if len(replies) > 0 {
		content.Label = label
		content.Body = strings.Join(replies, "\n\n")
	}
	rec.entry.Values = []activity.Value{{
		Content:     content,
		WaitTargets: targets, WaitReason: reason, Live: active,
	}}
	activity.Identify(rec.entry.Values, rec.entry.Seq)
}

func (c *directNativeConnection) agentWaitTimingLocked(threadID, turnID string, floor time.Time) sessionpresentation.WaitTiming {
	turn, ok := c.agentWaits[threadID]
	if !ok || turn.id != turnID {
		return sessionpresentation.WaitTiming{}
	}
	if !turn.timingValid || !turn.timingFloor.Equal(floor) {
		turn.timing = agentWaitTiming(turn.records, floor)
		turn.timingFloor, turn.timingValid = floor, true
		c.agentWaits[threadID] = turn
	}
	return turn.timing
}

// agentWaitTiming merges intersecting native intervals. Since is the opening
// of the active union, not the start of the most recent wait call.
func agentWaitTiming(records []*directItemRecord, floor time.Time) sessionpresentation.WaitTiming {
	type interval struct{ start, end time.Time }
	var intervals []interval
	for _, rec := range records {
		start := rec.waitStarted
		if start.Before(floor) {
			start = floor
		}
		if rec.waitCompleted.IsZero() || rec.waitCompleted.After(start) {
			intervals = append(intervals, interval{start, rec.waitCompleted})
		}
	}
	slices.SortFunc(intervals, func(a, b interval) int { return a.start.Compare(b.start) })
	var timing sessionpresentation.WaitTiming
	var union interval
	for _, next := range intervals {
		if union.end.IsZero() && !union.start.IsZero() {
			break
		}
		if union.start.IsZero() || next.start.After(union.end) {
			timing.Elapsed += union.end.Sub(union.start)
			union = next
		} else if next.end.IsZero() || next.end.After(union.end) {
			union.end = next.end
		}
	}
	if union.end.IsZero() {
		timing.Since = union.start
	} else {
		timing.Elapsed += union.end.Sub(union.start)
	}
	return timing
}

func (c *directNativeConnection) finishAgentWaitsLocked(threadID, turnID, outcome string) sessionpresentation.WaitTiming {
	turn := c.agentWaits[threadID]
	if turn.id != turnID {
		return sessionpresentation.WaitTiming{}
	}
	if len(turn.records) == 0 {
		return sessionpresentation.WaitTiming{Elapsed: turn.elapsed}
	}
	now := time.Now()
	for _, rec := range turn.records {
		if !rec.waitCompleted.IsZero() {
			continue
		}
		rec.waitCompleted = now
		rec.entry.Live, rec.entry.Running = false, false
		rec.entry.Values = slices.Clone(rec.entry.Values)
		value := &rec.entry.Values[0]
		value.Live = false
		value.Body = strings.Replace(value.Body, "Waiting", "Finished waiting", 1)
		if outcome == "interrupted" || outcome == "failed" {
			value.WaitReason = outcome
		}
		rec.entry.Text = value.Body
		rec.entry.Revision++
	}
	timing := agentWaitTiming(turn.records, time.Time{})
	turn.records, turn.elapsed, turn.timingValid = nil, timing.Elapsed, false
	c.agentWaits[threadID] = turn
	return timing
}
