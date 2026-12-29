package connector

import (
	"context"
	json "encoding/json/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

func TestGeminiConnector(t *testing.T) {
	// A worker on stdio. No ACP agent, Codex credentials or running daemon.
	const script = `#!/bin/sh
read -r header
case "$header" in
  *'"op":"sync"'* )
    case "$header" in
      *'"params":{}'*|*'"cookies":"private"'*) echo '{"result":{"accounts":[{"id":"a","email":"test@example.com","cookies":"private"}],"synced":["a"]}}';;
      *) echo '{"error":"private"}';;
    esac;;
  *'"accountId":"a"'* )
    echo '{"result":{"ready":true}}'
    read -r frame
    case "$frame" in *'"audio":["AAE="]'*) ;; *) exit 1;; esac
    echo '{"result":{"text":"hello"}}'
    echo '{"result":{"sent":true}}'
    read -r frame
    case "$frame" in *'"stop":true'*) echo '{"result":{"text":"Hello.","done":true}}';; esac;;
esac
`
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	worker := filepath.Join(dir, "runner")
	if err := os.WriteFile(worker, []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "private", "token")
	c, err := New(Options{SocketPath: filepath.Join(dir, "missing"), TokenFile: path, GeminiRunner: worker})
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	token := readToken(t, path)
	accounts := func(handler http.Handler, key, body string, want int) {
		t.Helper()
		rec := httptest.NewRecorder()
		req := httptest.NewRequest(http.MethodPost, controlapi.ResourcePath+"gemini/accounts", strings.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+key)
		handler.ServeHTTP(rec, req)
		reply := rec.Body.String()
		if rec.Code != want || strings.Contains(reply, "private") || want == 200 && (!strings.Contains(reply, "test@example.com") || !strings.Contains(reply, `"synced":["a"]`)) {
			t.Errorf("accounts: got %d %s", rec.Code, reply)
		}
	}
	disabled, otherPath := connect(t, filepath.Join(dir, "missing"))
	accounts(disabled, readToken(t, otherPath), "{}", http.StatusNotFound)
	accounts(c, "wrong", "{}", http.StatusUnauthorized)
	accounts(c, token, "[1]", http.StatusBadRequest)
	accounts(c, token, `{"op":"speech","accountId":"a"}`, http.StatusBadGateway)
	// A connecting browser discovers accounts even while another tab syncs.
	var tabs sync.WaitGroup
	for _, body := range []string{`{"cookies":"private"}`, "{}"} {
		tabs.Go(func() { accounts(c, token, body, http.StatusOK) })
	}
	tabs.Wait()

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	server := httptest.NewServer(c)
	defer server.Close()
	read := func(ws *websocket.Conn) controlapi.DictationEvent {
		t.Helper()
		_, data, err := ws.Read(ctx)
		var event controlapi.DictationEvent
		if err != nil || json.Unmarshal(data, &event) != nil {
			t.Fatal("dictation read", err)
		}
		return event
	}
	invalid := dialDictation(t, server.URL, map[string]string{"geminiAccountId": "a", "thread": "other", "token": token})
	if read(invalid).Failure == "" {
		t.Fatal("ambiguous target accepted")
	}
	ws := dialDictation(t, server.URL, map[string]string{"geminiAccountId": "a", "token": token})
	if !read(ws).Ready {
		t.Fatal("mic not ready")
	}
	if err := ws.Write(ctx, websocket.MessageText, []byte(`{"audio":"AAE="}`)); err != nil {
		t.Fatal(err)
	}
	if event := read(ws); event.Text != "hello" || event.Done {
		t.Fatalf("draft: %+v", event)
	}
	accounts(c, token, `{"cookies":"private"}`, http.StatusOK)
	if err := ws.Write(ctx, websocket.MessageText, []byte(`{"stop":true}`)); err != nil {
		t.Fatal(err)
	}
	if event := read(ws); event.Text != "Hello." || !event.Done {
		t.Fatalf("result: %+v", event)
	}
}
