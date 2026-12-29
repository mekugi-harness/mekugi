package connector

import (
	json "encoding/json/v2"
	"net/http"

	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

func (c *Connector) dictation(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet || !hasSubprotocol(r, controlapi.DictationProtocol) {
		http.Error(w, "The dictation WebSocket subprotocol is required.", http.StatusUpgradeRequired)
		return
	}
	ws, ok := c.admitWebSocket(w, r, controlapi.DictationProtocol)
	if !ok {
		return
	}
	defer ws.close()
	ws.conn.SetReadLimit(controlapi.DictationFrameLimit)
	fail := func(message string) {
		_ = controlapi.WriteDictation(ws.ctx, ws.conn, controlapi.DictationEvent{Failure: message})
	}
	delete(ws.params, "token")
	if raw, gemini := ws.params["geminiAccountId"]; gemini {
		var id string
		if c.geminiRunner == "" || len(ws.params) != 1 || json.Unmarshal(raw, &id) != nil || id == "" {
			fail("Gemini Web dictation is unavailable.")
			return
		}
		ws.stopInitialize()
		if err := c.geminiSpeech(ws.ctx, id, ws.conn); err != nil && ws.ctx.Err() == nil {
			fail("Gemini dictation failed. Check the selected account and try again.")
		}
		return
	}
	if raw, agent := ws.params["agentId"]; agent {
		var agentID string
		if c.acp == nil || len(ws.params) != 1 || json.Unmarshal(raw, &agentID) != nil || agentID == "" {
			fail("Agent dictation is unavailable.")
			return
		}
		ws.stopInitialize()
		if err := c.acp.ServeDictation(ws.ctx, agentID, ws.conn); err != nil && ws.ctx.Err() == nil {
			fail(err.Error())
		}
		return
	}
	// Forward only the selected target, never the browser's credential.
	data, err := json.Marshal(ws.params)
	if err != nil {
		return
	}
	upstream, err := controlapi.DialDictation(ws.initializeCtx, c.transport, data)
	if err != nil {
		fail("The session server does not support dictation.")
		return
	}
	defer upstream.CloseNow()
	ws.stopInitialize()
	done := make(chan struct{})
	go func() {
		defer close(done)
		defer ws.cancel()
		relay(ws.ctx, ws.conn, upstream)
	}()
	relay(ws.ctx, upstream, ws.conn)
	ws.cancel()
	<-done
}
