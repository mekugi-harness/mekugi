package launch

import (
	"cmp"
	"context"
	"strings"
)

type directPrediction struct {
	turn, text string
	attempted  bool
	pending    bool
	gen        uint64
	cancel     context.CancelFunc
}

// A reset invalidates and cancels the current attempt to reclaim the slot.
func (c *directNativeConnection) resetPredictionLocked(turn string) {
	p := &c.prediction
	p.gen++
	if p.cancel != nil {
		p.cancel()
	}
	*p = directPrediction{turn: turn, gen: p.gen}
}

func (c *directNativeConnection) predictionAllowedLocked(thread, turn string) bool {
	return !c.closed && !c.predictionsDisabled && !c.archived && !c.busy &&
		c.opts.profile == "" && c.modelProvider != geminiWebProvider &&
		thread != "" && thread == c.mainThread &&
		(c.family == nil || c.family.Root == thread) &&
		cmp.Or(c.inputThread, c.mainThread) == thread && cmp.Or(c.displayedThread, c.mainThread) == thread &&
		turn != "" && turn == c.prediction.turn && len(c.mainQueue.pending) == 0 &&
		len(c.threadMeta[thread].followUps) == 0
}

// requestPrediction stages a native sample without blocking terminal input or
// serializing other commands behind the auxiliary model response.
func (c *directNativeConnection) requestPrediction(thread, turn string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.prediction.pending || c.prediction.attempted || !c.predictionAllowedLocked(thread, turn) {
		return
	}
	ctx, cancel := context.WithCancel(c.ctx)
	c.prediction.gen++
	c.prediction.cancel, c.prediction.pending, c.prediction.attempted = cancel, true, true
	c.publishLocked()
	go c.samplePrediction(c.prediction.gen, thread, turn, ctx, cancel)
}

func (c *directNativeConnection) samplePrediction(gen uint64, thread, turn string, ctx context.Context, cancel context.CancelFunc) {
	defer cancel()
	var reply struct {
		Text string `json:"text"`
	}
	err := c.wire.Call(ctx, "thread/prediction/request", map[string]any{
		"threadId": thread, "sourceTurnId": turn, "automatic": true,
	}, &reply)
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.prediction.gen != gen {
		return
	}
	c.prediction.pending, c.prediction.cancel = false, nil
	if err == nil && c.prediction.attempted && c.predictionAllowedLocked(thread, turn) {
		c.prediction.text = strings.TrimSpace(reply.Text)
	}
	c.publishLocked()
}

func (c *nativeClient) acquirePrediction() {
	frame := c.event.Frame
	view := c.renderer.frame.View
	turn := frame.Facts.PredictionTurn
	if turn == "" || !c.notifications.focused ||
		c.renderer.terminal.Main.PredictionsDisabled || !view.Draft.Available ||
		view.Main.ID != view.Input.ID || view.Main.ID != view.Displayed.ID ||
		view.Questions.Call != nil || view.Approvals.Open || len(frame.Questions)+len(frame.Approvals) != 0 ||
		frame.Facts.Busy || len(view.Pending.Queued) != 0 || !c.inputAvailable() {
		return
	}
	editor := c.editor("main")
	if editor.Text == "" && len(editor.Images) == 0 {
		c.connection.requestPrediction(view.Main.ID, turn)
	}
}
