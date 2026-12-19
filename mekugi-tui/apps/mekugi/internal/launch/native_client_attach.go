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
	previous := c.renderer.terminal
	terminal := c.renderer.views.NewAttachment(previous.Transcript.Painter.Theme)
	// Reconnecting keeps the same raw pane, so there is no new OSC 10/11 query.
	terminal.Transcript.Painter.Theme = previous.Transcript.Painter.Theme
	terminal.Transcript.Painter.Colors = previous.Transcript.Painter.Colors
	terminal.Agents.Painter.Theme = previous.Agents.Painter.Theme
	terminal.Agents.Painter.Colors = previous.Agents.Painter.Colors
	terminal.Faint = previous.Faint
	terminal.Frame.Clipboard = previous.Frame.Clipboard
	terminal.Width, terminal.Height = previous.Width, previous.Height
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
