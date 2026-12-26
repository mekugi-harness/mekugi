package connector

import (
	"context"
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

func dialDictation(t *testing.T, remote string, params map[string]string) *websocket.Conn {
	t.Helper()
	conn, _, err := websocket.Dial(t.Context(), remote+controlapi.DictationPath, &websocket.DialOptions{Subprotocols: []string{controlapi.DictationProtocol}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.CloseNow() })
	data, _ := json.Marshal(params)
	init, _ := json.Marshal(&controlapi.RPCMessage{JSONRPC: "2.0", ID: []byte("1"), Method: "initialize", Params: data})
	if err := conn.Write(t.Context(), websocket.MessageText, init); err != nil {
		t.Fatal(err)
	}
	return conn
}

func TestDictationConnector(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	socket, _ := upstream(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != controlapi.DictationPath || r.Header.Get(controlapi.ProtocolHeader) != controlapi.ProtocolVersion {
			t.Error("wrong endpoint")
		}
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{controlapi.DictationProtocol}})
		if err != nil {
			t.Error(err)
			return
		}
		defer ws.CloseNow()
		_, data, err := ws.Read(ctx)
		if err != nil || string(data) != `{"thread":"selected"}` {
			t.Error("expected only thread target", err)
			return
		}
		if err := controlapi.WriteDictation(ctx, ws, controlapi.DictationEvent{Ready: true}); err != nil {
			t.Error(err)
			return
		}
		for _, want := range []string{`{"audio":"AAE="}`, `{"stop":true}`} {
			_, data, err := ws.Read(ctx)
			if err != nil || string(data) != want {
				t.Error("expected frame", err)
				return
			}
		}
		if err := controlapi.WriteDictation(ctx, ws, controlapi.DictationEvent{Text: "hello", Done: true}); err != nil {
			t.Error(err)
		}
	}))
	c, path := connect(t, socket)
	server := httptest.NewServer(c)
	defer server.Close()
	token := readToken(t, path)
	for _, params := range []map[string]string{{"thread": "selected", "token": "bad"}, {"agentId": "unknown", "token": token}} {
		ws := dialDictation(t, server.URL, params)
		_, msg, err := ws.Read(ctx)
		var failure struct {
			Failure string               `json:"failure"`
			Error   *controlapi.RPCError `json:"error"`
		}
		if err != nil || json.Unmarshal(msg, &failure) != nil || failure.Failure == "" && failure.Error == nil {
			t.Error("did not reject invalid target or token", err)
		}
	}
	conn := dialDictation(t, server.URL, map[string]string{"thread": "selected", "token": token})
	read := func() controlapi.DictationEvent {
		_, msg, err := conn.Read(ctx)
		var event controlapi.DictationEvent
		if err != nil || json.Unmarshal(msg, &event) != nil {
			t.Fatal("read failed", err)
		}
		return event
	}
	if !read().Ready {
		t.Fatal("not ready")
	}
	for _, data := range []string{`{"audio":"AAE="}`, `{"stop":true}`} {
		if err := conn.Write(ctx, websocket.MessageText, []byte(data)); err != nil {
			t.Fatal(err)
		}
	}
	if e := read(); !e.Done || e.Text != "hello" {
		t.Fatal(e)
	}
}
