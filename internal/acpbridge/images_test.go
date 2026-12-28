package acpbridge

import (
	"bytes"
	"image"
	"image/png"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestMarkdownImageScope(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	cwd := filepath.Join(home, "work")
	brain := filepath.Join(home, ".gemini", "antigravity-cli", "brain")
	artifact := filepath.Join(brain, "active", "proposal.png")
	other := filepath.Join(brain, "other", "proposal.png")
	var data bytes.Buffer
	if err := png.Encode(&data, image.NewRGBA(image.Rect(0, 0, 2, 2))); err != nil {
		t.Fatal(err)
	}
	for _, file := range []string{artifact, other, filepath.Join(home, "outside.png"),
		filepath.Join(cwd, "not published.png"), filepath.Join(cwd, "tool image.png"), filepath.Join(cwd, "receipt.png")} {
		if err := os.MkdirAll(filepath.Dir(file), 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(file, data.Bytes(), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.Symlink(other, filepath.Join(cwd, "escape.png")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(cwd, "text.png"), []byte("not an image"), 0o600); err != nil {
		t.Fatal(err)
	}
	key := sessionKey{agentID: "agy", sessionID: "active"}
	sess := &sessionState{cwd: cwd, items: []sessionItem{
		{Kind: "assistant", Text: "![proposal](" + artifact + ") ![other](" + other + ") ![](../outside.png) ![](escape.png) ![](text.png)"},
	}}
	sess.applyUpdateLocked([]byte(`{"sessionUpdate":"tool_call","toolCallId":"message","rawInput":{
		"ToolName":"send_message_to_user_async","Arguments":{"message":"![tool](tool%20image.png)"},
		"message":"![not published](not%20published.png)"}}`), AgentConfig{}, false)
	_, effect := sess.applyUpdateLocked([]byte(`{"sessionUpdate":"tool_call","toolCallId":"cell","status":"failed",
		"rawInput":{"ServerName":"mekugi-code-mode","ToolName":"wait","Arguments":{"cell_id":"2"}},
		"rawOutput":{"text":"Script failed"}}`), AgentConfig{}, true)
	if effect == nil || effect.receiptCode != "wait:2" {
		t.Fatalf("missing wait receipt: %+v", effect)
	}
	sess.attachReceiptLocked("cell", codeModeReceipt{Items: []byte(`[{"type":"agentMessage","delivery":"async","text":"![result](receipt.png)"}]`)})
	b := &Bridge{
		agents:   map[string]*agentProcess{"agy": {cfg: AgentConfig{Kind: "agy"}}},
		sessions: map[sessionKey]*sessionState{key: sess},
	}
	for _, tc := range []struct {
		path, session string
		status        int
	}{
		{artifact, "active", 200},
		{"tool%20image.png", "active", 200},
		{"receipt.png", "active", 200},
		{artifact, "unknown", 404},
		{other, "active", 404},
		{"not%20published.png", "active", 404},
		{"../outside.png", "active", 404},
		{"escape.png", "active", 404},
		{"text.png", "active", 404},
		{"https://example.invalid/x.png", "active", 404},
	} {
		body := url.Values{"agentId": {"agy"}, "sessionId": {tc.session}, "path": {tc.path}}
		req := httptest.NewRequest(http.MethodPost, "/", strings.NewReader(body.Encode()))
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		rec := httptest.NewRecorder()
		b.ServeMarkdownImage(rec, req)
		if rec.Code != tc.status || (tc.status == 200 && (!bytes.Equal(rec.Body.Bytes(), data.Bytes()) || rec.Header().Get("Content-Type") != "image/png")) {
			t.Errorf("%s %s: got %d (%s), want %d", tc.session, tc.path, rec.Code, rec.Header().Get("Content-Type"), tc.status)
		}
	}
}

func TestGeminiMarkdownVideo(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	key := sessionKey{agentID: "gemini", sessionID: "owned"}
	b.sessions[key] = &sessionState{items: []sessionItem{
		{Kind: "assistant", Text: "![Generated video](gemini-video/123.mp4)"},
	}}
	params := map[string]string{"agentId": "gemini", "sessionId": "owned", "path": "gemini-video/123.mp4"}
	client := connectBridgeWS(t, b)
	if resp := client.call("session/video", params); resp.Error == nil {
		t.Fatal("private video method exposed on ACP proxy")
	}
	body := url.Values{"agentId": {"gemini"}, "sessionId": {"owned"}, "path": {"gemini-video/123.mp4"}}
	req := httptest.NewRequest(http.MethodPost, "/", strings.NewReader(body.Encode()))
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	rec := httptest.NewRecorder()
	b.ServeMarkdownImage(rec, req)
	if rec.Code != 200 || rec.Header().Get("Content-Type") != "video/mp4" || !bytes.Contains(rec.Body.Bytes(), []byte("ftypmp42")) {
		t.Fatalf("video response: %d %s", rec.Code, rec.Header().Get("Content-Type"))
	}
}

func TestGeminiAsyncReceiptProjection(t *testing.T) {
	var sess sessionState
	update := []byte(`{"sessionUpdate":"tool_call_update","toolCallId":"devbox-message:m","status":"completed",
		"mekugiItems":[{"type":"agentMessage","id":"m","delivery":"async","text":"Working"}]}`)
	for range 2 {
		sess.applyUpdateLocked(update, AgentConfig{Kind: "gemini"}, false)
	}
	if len(sess.items) != 1 || sess.items[0].toolMessage != "Working" || len(sess.items[0].MekugiItems) == 0 {
		t.Fatalf("unexpected Gemini snapshot: %+v", sess.items)
	}
}
