package launch

import (
	"net/http"
	"slices"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
)

func (c *nativeClient) readStream(connection nativeSessionConnection) {
	// Hand off each frame before its following terminal outcome.
	c.workers.Go(func() {
		for {
			event, err := connection.Next()
			message := nativeClientMessage{err: err}
			if err == nil {
				message.event = &event
			}
			select {
			case c.runtime.messages <- message:
			case <-c.ctx.Done():
				return
			}
			if err != nil {
				return
			}
		}
	})
}

func (c *nativeClient) clientForConnection(connection nativeSessionConnection) *nativeClient {
	terminal := c.renderer.views.NewAttachment(c.renderer.terminal.Transcript.Painter.Theme)
	terminal.Faint = c.renderer.terminal.Faint
	terminal.Frame.Clipboard = c.renderer.terminal.Frame.Clipboard
	terminal.Width, terminal.Height = c.renderer.terminal.Width, c.renderer.terminal.Height
	return &nativeClient{connection: connection, renderer: nativeClientRenderer{terminal: terminal, views: c.renderer.views}}
}

func (c *nativeClient) displayThread(thread sessionpresentation.Thread) {
	c.reloadChild = ""
	c.enqueue(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{Version: c.event.Frame.View.Version, Thread: thread}}, nil, nil)
}

// finishPendingCalls runs after request workers join. A dispatched request keeps
// its actual outcome; queued requests are definitively unadmitted and restore in
// original order. Detachment never retries a mutation.
func (c *nativeClient) finishPendingCalls() {
	if c.runtime != nil {
		for lane := range nativeCallLanes {
			if call := c.request(lane); call != nil {
				c.requests[lane] = nil
				if call.after != nil {
					call.after(call.err)
				}
			}
		}
	}
	refusal := &sessionapi.NativeFailure{Status: http.StatusConflict, Reason: "The native view closed before admission"}
	for _, v := range slices.Backward(c.calls) {
		if v.after != nil {
			v.after(refusal)
		}
	}
	c.calls = nil
}
