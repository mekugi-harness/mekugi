package launch

import (
	"context"
	"errors"
	"io"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	changeui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

const (
	nativeSemanticCall = iota
	nativeInputCall
	nativeObservationCall
	nativeReceiptCall
	nativeCancellationCall
	nativeNavigationCall
	nativePreferenceCall
	nativeAcquisitionCall
	nativeCallLanes
)

// The physical terminal owns one active native client over one app-server
// connection. Independent call lanes keep navigation, observation, and input
// admission from blocking each other.
type nativeClientRuntime struct {
	previews imagePreviews
	ctx      context.Context
	active   *nativeClient
	messages chan nativeClientMessage
	results  chan *nativeClientCall
	editors  map[[2]string]*composer.Editor
}

type nativeClientMessage struct {
	dictation   *dictationUpdate
	reconnected nativeSessionConnection
	event       *sessionapi.NativeEvent
	clipboard   *nativeClipboardResult
	restoration *nativeRestoredEffect
	err         error
}

func (r *nativeClientRuntime) decode(key byte, now time.Time) {
	c := r.active
	if c.reconnecting {
		if key == 3 && !c.renderer.terminal.Main.InterruptLocked {
			c.quit = true
		}
		return
	}
	if event := c.renderer.terminal.Decoder.Feed(key, now); event.Kind != terminalsession.NoInput {
		c.queueInput(event)
	}
}

// drainKeys settles queued continuations before expiring a lone Escape. Bound
// the drain so sustained input cannot starve rendering or host events; reaching
// the budget defers expiry until a later tick observes an empty input queue.
func (r *nativeClientRuntime) drainKeys(keys <-chan byte, now time.Time) {
	for range 256 {
		select {
		case key, ok := <-keys:
			if !ok {
				// Let the loop dispatch drained input before observing EOF.
				return
			}
			r.decode(key, time.Now())
		default:
			c := r.active
			if c.renderer.terminal.Decoder.Escape(now) {
				c.queueInput(terminalsession.Input{Kind: terminalsession.KeyInput, Text: "\x1b"})
			}
			return
		}
	}
}

func nativeCallLane(operation sessionapi.NativeOperation) int {
	switch {
	// Serialize draft saves with submissions and quit, including back-to-back Ctrl+C.
	case operation.SaveDraft != nil, operation.Answers != nil,
		operation.Command != nil && *operation.Command == "/quit",
		operation.Composer != nil && !strings.HasPrefix(strings.TrimSpace(operation.Composer.Draft.Text), "/"):
		return nativeInputCall
	case operation.Output != nil:
		return nativeObservationCall
	case operation.DetailOutput != nil || operation.Completion != nil || operation.ReviewFile != nil:
		return nativeAcquisitionCall
	case operation.Receipt != nil:
		return nativeReceiptCall
	case operation.Interrupt != nil || operation.Resume != nil && operation.Resume.Kind == sessionpresentation.ResumeCancel:
		return nativeCancellationCall
	case operation.Preferences != nil:
		return nativePreferenceCall
	case operation.Display != nil || operation.Focused != nil:
		return nativeNavigationCall
	default:
		return nativeSemanticCall
	}
}

func (c *nativeClient) request(lane int) *nativeClientCall {
	return c.requests[lane]
}

func (r *nativeClientRuntime) start(c *nativeClient, stdout io.Writer) {
	c.ctx, c.stop = context.WithCancel(r.ctx)
	c.runtime = r
	c.notifications.out, c.notifications.focused = stdout, true
	if c.ownedImages == nil {
		c.ownedImages = make(map[string]bool)
	}
	c.readStream(c.connection)
}

func (r *nativeClientRuntime) deliver(message nativeClientMessage) error {
	c := r.active
	switch {
	case message.reconnected != nil:
		c.notifications.clearTerminalStatus(&c.feedback)
		c.retire()
		next := c.clientForConnection(message.reconnected)
		// A never-submitted Main can acquire a new native ID. Keep its
		// editor and register it under the replacement's first frame.
		if source := message.reconnected.replacedDraftThread(); source != "" && source == c.event.Frame.View.Main.ID && c.editors["main"] != nil {
			delete(r.editors, [2]string{c.event.Frame.View.Info.Workspace, source})
			next.editors = map[string]*composer.Editor{"main": c.editors["main"]}
		}
		next.renderer.terminal.Frame.Images = c.renderer.terminal.Frame.Images
		r.previews.reset()
		r.active = next
		r.start(next, c.notifications.out)
		next.ownedImages, next.unknown = c.ownedImages, c.unknown
	case message.event != nil:
		c.accept(*message.event)
	case message.dictation != nil:
		c.updateDictation(*message.dictation)
	case message.clipboard != nil:
		c.clipboardResult(*message.clipboard)
	case message.restoration != nil:
		c.restorationResult(*message.restoration)
	case message.err != nil:
		err := message.err
		if !c.reconnecting && !c.quit && r.ctx.Err() == nil && controlapi.NativeServerDisconnected(err) {
			c.reconnecting = true
			c.refresh(time.Now())
			c.workers.Go(func() {
				connection, err := c.connection.Reconnect(c.ctx)
				select {
				case r.messages <- nativeClientMessage{reconnected: connection, err: err}:
				case <-c.ctx.Done():
					if connection != nil {
						connection.Close()
					}
				}
			})
			return nil
		}
		if !c.reconnecting && errors.Is(err, io.EOF) {
			err = errors.New("native server connection closed")
		}
		if outcome, ok := errors.AsType[*sessionapi.NativeExit](err); ok && outcome.Code == 0 {
			c.quit = true
			return nil
		}
		return err
	}
	return nil
}

// Reserve input capacity per composer. The runtime still sends input requests
// serially, including when /clear has displayed a new thread before its request settles.
func (c *nativeClient) inputAvailable() bool {
	if c.runtime == nil {
		return true
	}
	thread := c.event.Frame.View.Input.ID
	reserved := func(call *nativeClientCall) bool {
		if call == nil {
			return false
		}
		if input := call.operation.Composer; input != nil {
			return thread == "" || input.Intent.Thread == "" || input.Intent.Thread == thread
		}
		return call.operation.Answers != nil
	}
	return !slices.ContainsFunc(c.requests[:], reserved) && !slices.ContainsFunc(c.calls, reserved)
}

func (r *nativeClientRuntime) schedule() {
	c := r.active
	if c.closed || c.reconnecting {
		return
	}
	if c.request(nativeAcquisitionCall) == nil && !slices.ContainsFunc(c.calls, func(call *nativeClientCall) bool { return nativeCallLane(call.operation) == nativeAcquisitionCall }) {
		c.acquireCompletion()
	}
	c.acquirePrediction()
	for i := 0; i < len(c.calls); {
		call := c.calls[i]
		lane := nativeCallLane(call.operation)
		input := lane == nativeInputCall || call.operation.Composer != nil
		if c.requests[lane] != nil || input && slices.ContainsFunc(c.requests[:], func(pending *nativeClientCall) bool {
			return pending != nil && (nativeCallLane(pending.operation) == nativeInputCall || pending.operation.Composer != nil)
		}) {
			i++
			continue
		}
		c.calls = slices.Delete(c.calls, i, i+1)
		c.requests[lane] = call
		r.send(call, call.operation)
	}
}

func (r *nativeClientRuntime) send(call *nativeClientCall, operation sessionapi.NativeOperation) {
	c := r.active
	ctx, cancel := context.WithCancel(c.ctx)
	call.cancel, call.complete = cancel, false
	if operation.Preferences != nil {
		call.preferenceWritten = make(chan struct{})
	}
	connection := c.connection
	c.workers.Go(func() {
		defer cancel()
		call.result, call.err = connection.Send(ctx, call.target, operation)
		if call.preferenceWritten != nil {
			close(call.preferenceWritten)
		}
		select {
		case r.results <- call:
		case <-c.ctx.Done():
		}
	})
}

func (r *nativeClientRuntime) settle() {
	c := r.active
	for lane, call := range c.requests {
		if call == nil || !call.complete {
			continue
		}
		version := c.event.Frame.View.Version
		// A failed interrupt can still transfer queued drafts. Wait for the
		// frame carrying them before allowing reload to retire this client.
		settled := call.discard || call.err != nil && !call.restoresWaiting() ||
			version.Attachment == call.result.Version.Attachment && version.Revision >= call.result.Version.Revision
		if call.operation.Output != nil && call.err == nil && !call.hydrated && !call.discard {
			// Only a delivered catch-up marker permits read reacquisition. Read
			// one unresolved identity at a time so a large batch cannot repeatedly
			// evict its own earlier results. Keep the original call and callback.
			if settled && call.reacquire && (call.outputLost || call.reading != nil && !slices.Contains(call.unresolved, *call.reading)) {
				call.reading = new(call.unresolved[0])
				call.outputLost = false
				operation := call.operation
				output := *operation.Output
				output.Demands = []activity.OutputDemand{*call.reading}
				operation.Output = &output
				r.send(call, operation)
			}
			settled = false
		}
		if !settled {
			continue
		}
		c.requests[lane] = nil
		if call.discard {
			call.err = nil
		}
		if req := call.operation.ReviewFile; req != nil && !call.discard && req.Thread == c.event.Frame.View.Displayed.ID {
			if pane, ok := c.renderer.terminal.Auxiliary.(*changeui.Pane); ok {
				pane.ApplyPatch(*req, call.result.ReviewPatch, call.err)
				call.err = nil // The file section reports its own acquisition failure.
			}
		}
		if call.after != nil {
			call.after(call.err)
		}
		if call.err != nil {
			c.feedback.Set(call.err.Error(), true, time.Now())
		} else {
			if receipt := call.operation.Receipt; receipt != nil {
				c.ackEffect = max(c.ackEffect, receipt.Effect)
			}
			if call.next != nil {
				// The continuation consumes the originating editor, even when an
				// independent display request has selected another input meanwhile.
				c.withInput(call.nextInput, call.nextView, call.nextEditor, func() { c.continueKey(*call.next) })
			}
		}
		c.refresh(time.Now())
	}
}

func (c *nativeClient) retire() {
	if c.closed {
		return
	}
	c.closed = true
	c.stop()
	c.connection.Close()
	c.workers.Wait()
	c.finishPendingCalls()
	c.renderer.terminal.Diff.Close()
	c.renderer.terminal.Prompts.Secret = composer.Editor{}
	c.secrets, c.prompts = nil, nativeClientPrompts{}
}

func (r *nativeClientRuntime) close() {
	r.active.retire()
	if state := r.active.reload; state != nil {
		state.capture(r.active)
	}
	for path := range r.active.ownedImages {
		_ = os.Remove(path)
	}
}
