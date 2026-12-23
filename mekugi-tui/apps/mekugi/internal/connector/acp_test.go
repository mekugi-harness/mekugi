package connector_test

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/acpbridge"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/connector"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

const connectorACPHelperEnv = "MEKUGI_CONNECTOR_ACP_HELPER"

// TestHelperProcess acts as a minimal fake stdio ACP server for connector tests.
func TestHelperProcess(t *testing.T) {
	if os.Getenv(connectorACPHelperEnv) != "1" {
		return
	}
	reader := bufio.NewReaderSize(os.Stdin, 1<<20)
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) > 0 {
			var msg sessionapi.RPCMessage
			if json.Unmarshal(line, &msg) == nil && msg.Method != "" {
				var result jsontext.Value
				switch msg.Method {
				case "initialize":
					result = jsontext.Value(`{"protocolVersion":1,"agentInfo":{"name":"connector-fake-acp","version":"1.0"},"agentCapabilities":{"loadSession":true},"authMethods":[]}`)
				case "session/list":
					result = jsontext.Value(`{"sessions":[{"sessionId":"s-1"}]}`)
				default:
					result = jsontext.Value(`{}`)
				}
				reply, _ := json.Marshal(&sessionapi.RPCMessage{
					JSONRPC: "2.0",
					ID:      msg.ID,
					Result:  result,
				})
				_, _ = os.Stdout.Write(append(reply, '\n'))
			}
		}
		if err != nil {
			break
		}
	}
	os.Exit(0)
}

func newACPConnector(t *testing.T, figDir string, origins ...string) (*connector.Connector, string) {
	t.Helper()
	t.Setenv(connectorACPHelperEnv, "1")
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	bridge, err := acpbridge.New(acpbridge.Config{
		Agents: []acpbridge.AgentConfig{{
			ID:      "fake",
			Label:   "Fake ACP",
			Kind:    "acp",
			Command: os.Args[0],
			Args:    []string{"-test.run=^TestHelperProcess$"},
		}},
		FigureDir: figDir,
	})
	if err != nil {
		t.Fatalf("acpbridge.New: %v", err)
	}
	tokenPath := filepath.Join(dir, "private", "token")
	socketPath := filepath.Join(dir, "control.sock")
	c, err := connector.New(connector.Options{
		SocketPath: socketPath,
		TokenFile:  tokenPath,
		Origins:    origins,
		ACPBridge:  bridge,
	})
	if err != nil {
		_ = bridge.Close()
		t.Fatalf("connector.New: %v", err)
	}
	t.Cleanup(func() {
		if err := c.Close(); err != nil {
			t.Error(err)
		}
	})
	data, err := os.ReadFile(tokenPath)
	if err != nil {
		t.Fatal(err)
	}
	return c, strings.TrimSpace(string(data))
}

func TestConnectorACPUnconfiguredReturns404(t *testing.T) {
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	c, err := connector.New(connector.Options{
		SocketPath: filepath.Join(dir, "control.sock"),
		TokenFile:  filepath.Join(dir, "private", "token"),
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = c.Close() }()

	rec := httptest.NewRecorder()
	c.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, sessionapi.ACPPath, nil))
	if rec.Code != http.StatusNotFound {
		t.Fatalf("unconfigured /api/acp status = %d, want 404", rec.Code)
	}

	rec = httptest.NewRecorder()
	c.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, sessionapi.ACPFiguresPath+"fig_1234", nil))
	if rec.Code != http.StatusNotFound {
		t.Fatalf("unconfigured /api/acp/figures/ status = %d, want 404", rec.Code)
	}
}

func TestConnectorACPAdmissionOriginTokenAndSubprotocol(t *testing.T) {
	c, token := newACPConnector(t, t.TempDir(), "https://ui.example")
	srv := httptest.NewServer(c)
	defer srv.Close()

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()

	// Disallowed origin -> 403
	_, resp, err := websocket.Dial(ctx, srv.URL+sessionapi.ACPPath, &websocket.DialOptions{
		Subprotocols: []string{sessionapi.ACPSubprotocol},
		HTTPHeader:   http.Header{"Origin": []string{"https://evil.example"}},
	})
	if err == nil || resp == nil || resp.StatusCode != http.StatusForbidden {
		t.Fatalf("disallowed origin: err=%v resp=%v, want 403", err, resp)
	}

	// Wrong subprotocol -> 426
	_, resp, err = websocket.Dial(ctx, srv.URL+sessionapi.ACPPath, &websocket.DialOptions{
		Subprotocols: []string{sessionapi.RPCSubprotocol},
		HTTPHeader:   http.Header{"Origin": []string{"https://ui.example"}},
	})
	if err == nil || resp == nil || resp.StatusCode != http.StatusUpgradeRequired {
		t.Fatalf("wrong subprotocol: err=%v resp=%v, want 426", err, resp)
	}

	// Query parameter rejected -> 400
	_, resp, err = websocket.Dial(ctx, srv.URL+sessionapi.ACPPath+"?token="+token, &websocket.DialOptions{
		Subprotocols: []string{sessionapi.ACPSubprotocol},
		HTTPHeader:   http.Header{"Origin": []string{"https://ui.example"}},
	})
	if err == nil || resp == nil || resp.StatusCode != http.StatusBadRequest {
		t.Fatalf("query param: err=%v resp=%v, want 400", err, resp)
	}

	// Invalid token in initialize -> JSON-RPC 401 refusal
	badConn, _, err := websocket.Dial(ctx, srv.URL+sessionapi.ACPPath, &websocket.DialOptions{
		Subprotocols: []string{sessionapi.ACPSubprotocol},
		HTTPHeader:   http.Header{"Origin": []string{"https://ui.example"}},
	})
	if err != nil {
		t.Fatalf("dial bad token conn: %v", err)
	}
	defer badConn.CloseNow()
	initBad, _ := json.Marshal(&sessionapi.RPCMessage{
		JSONRPC: "2.0",
		ID:      jsontext.Value(`"init-bad"`),
		Method:  "initialize",
		Params:  jsontext.Value(`{"token":"wrong"}`),
	})
	if err := badConn.Write(ctx, websocket.MessageText, initBad); err != nil {
		t.Fatal(err)
	}
	_, badReplyData, err := badConn.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	var badReply sessionapi.RPCMessage
	if err := json.Unmarshal(badReplyData, &badReply); err != nil || badReply.Error == nil || badReply.Error.Data == nil || badReply.Error.Data.Status != http.StatusUnauthorized {
		t.Fatalf("invalid token reply = %s, err=%v, want 401", badReplyData, err)
	}

	// Valid origin + subprotocol + token -> initialize succeeds with agents and RPC works
	conn, _, err := websocket.Dial(ctx, srv.URL+sessionapi.ACPPath, &websocket.DialOptions{
		Subprotocols: []string{sessionapi.ACPSubprotocol},
		HTTPHeader:   http.Header{"Origin": []string{"https://ui.example"}},
	})
	if err != nil {
		t.Fatalf("dial valid conn: %v", err)
	}
	defer conn.CloseNow()
	initParams, _ := json.Marshal(&struct {
		Token string `json:"token"`
	}{Token: token})
	initReq, _ := json.Marshal(&sessionapi.RPCMessage{
		JSONRPC: "2.0",
		ID:      jsontext.Value(`"init-ok"`),
		Method:  "initialize",
		Params:  initParams,
	})
	if err := conn.Write(ctx, websocket.MessageText, initReq); err != nil {
		t.Fatal(err)
	}
	_, initData, err := conn.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	var initResp sessionapi.RPCMessage
	if err := json.Unmarshal(initData, &initResp); err != nil || initResp.Error != nil {
		t.Fatalf("initialize failed: %s (%v)", initData, err)
	}
	var initResult struct {
		ProtocolVersion string                `json:"protocolVersion"`
		Agents          []acpbridge.AgentInfo `json:"agents"`
	}
	if err := json.Unmarshal(initResp.Result, &initResult); err != nil {
		t.Fatalf("unmarshal initialize result: %v", err)
	}
	if initResult.ProtocolVersion != "1" || len(initResult.Agents) != 1 || initResult.Agents[0].ID != "fake" || !initResult.Agents[0].Ready {
		t.Fatalf("unexpected initialize result: %+v", initResult)
	}

	// Proxied RPC works after initialize
	listReq, _ := json.Marshal(&sessionapi.RPCMessage{
		JSONRPC: "2.0",
		ID:      jsontext.Value(`"list-1"`),
		Method:  "session/list",
		Params:  jsontext.Value(`{"agentId":"fake"}`),
	})
	if err := conn.Write(ctx, websocket.MessageText, listReq); err != nil {
		t.Fatal(err)
	}
	_, listData, err := conn.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(listData), `"s-1"`) {
		t.Fatalf("unexpected session/list reply: %s", listData)
	}
}

func TestConnectorACPFiguresAuthTraversalAnd404(t *testing.T) {
	figDir := t.TempDir()
	figureBody := `{"kind":"diagram","id":"fig_ok_01"}`
	if err := os.WriteFile(filepath.Join(figDir, "fig_ok_01.json"), []byte(figureBody), 0o600); err != nil {
		t.Fatal(err)
	}
	secretFile := filepath.Join(filepath.Dir(figDir), "secret.json")
	if err := os.WriteFile(secretFile, []byte(`{"secret":true}`), 0o600); err != nil {
		t.Fatal(err)
	}

	c, token := newACPConnector(t, figDir, "https://ui.example")

	for _, tc := range []struct {
		name, method, path, origin, bearer string
		status                             int
	}{
		{"preflight ok", http.MethodOptions, "fig_ok_01", "https://ui.example", "", http.StatusNoContent},
		{"preflight bad origin", http.MethodOptions, "fig_ok_01", "https://evil.example", "", http.StatusForbidden},
		{"no token", http.MethodGet, "fig_ok_01", "https://ui.example", "", http.StatusUnauthorized},
		{"bad token", http.MethodGet, "fig_ok_01", "https://ui.example", "wrong", http.StatusUnauthorized},
		{"bad origin", http.MethodGet, "fig_ok_01", "https://evil.example", token, http.StatusForbidden},
		{"valid local", http.MethodGet, "fig_ok_01", "https://ui.example", token, http.StatusOK},
		{"non-browser valid", http.MethodGet, "fig_ok_01", "", token, http.StatusOK},
		{"not found", http.MethodGet, "fig_missing_99", "https://ui.example", token, http.StatusNotFound},
		{"traversal dots", http.MethodGet, "../secret", "https://ui.example", token, http.StatusBadRequest},
		{"traversal slash", http.MethodGet, "sub/fig_ok_01", "https://ui.example", token, http.StatusBadRequest},
		{"too short id", http.MethodGet, "abc", "https://ui.example", token, http.StatusBadRequest},
		{"post rejected", http.MethodPost, "fig_ok_01", "https://ui.example", token, http.StatusNotFound},
	} {
		t.Run(tc.name, func(t *testing.T) {
			req := httptest.NewRequest(tc.method, sessionapi.ACPFiguresPath+tc.path, nil)
			if tc.origin != "" {
				req.Header.Set("Origin", tc.origin)
			}
			if tc.bearer != "" {
				req.Header.Set("Authorization", "Bearer "+tc.bearer)
			}
			rec := httptest.NewRecorder()
			c.ServeHTTP(rec, req)
			if rec.Code != tc.status {
				t.Fatalf("status = %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
			if tc.status == http.StatusOK {
				if rec.Body.String() != figureBody {
					t.Fatalf("body = %q, want %q", rec.Body.String(), figureBody)
				}
				if rec.Header().Get("Content-Type") != "application/json" || rec.Header().Get("Cache-Control") != "private, max-age=60" {
					t.Fatalf("unexpected headers: %v", rec.Header())
				}
				if tc.origin != "" && rec.Header().Get("Access-Control-Allow-Origin") != tc.origin {
					t.Fatalf("missing Access-Control-Allow-Origin: %v", rec.Header())
				}
			}
		})
	}
}

func TestConnectorCLIWithACPConfigFlag(t *testing.T) {
	t.Setenv(connectorACPHelperEnv, "1")
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	figDir := filepath.Join(dir, "figures")
	if err := os.MkdirAll(figDir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(figDir, "fig_cli_1.json"), []byte(`{"ok":true}`), 0o600); err != nil {
		t.Fatal(err)
	}
	cfgBytes, err := json.Marshal(&acpbridge.Config{
		Agents: []acpbridge.AgentConfig{{
			ID:      "cli-fake",
			Label:   "CLI Fake",
			Kind:    "acp",
			Command: os.Args[0],
			Args:    []string{"-test.run=^TestHelperProcess$"},
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	cfgPath := filepath.Join(dir, "acp.json")
	if err := os.WriteFile(cfgPath, cfgBytes, 0o600); err != nil {
		t.Fatal(err)
	}

	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	diagnostics, done := make(diagnosticLines, 8), make(chan int, 1)
	socket := filepath.Join(dir, "s")
	go func() {
		done <- launch.RunConnector(ctx, []string{
			"--listen", "127.0.0.1:0",
			"--socket", socket,
			"--acp-agy=false",
			"--acp-config", cfgPath,
			"--acp-figure-dir", figDir,
		}, diagnostics)
	}()

	var ready string
	select {
	case ready = <-diagnostics:
	case code := <-done:
		t.Fatalf("connector exited early: %d", code)
	case <-time.After(5 * time.Second):
		t.Fatal("connector startup timed out")
	}
	address, _, _ := strings.Cut(strings.TrimPrefix(ready, "Connector listening on "), ". Token file:")
	tokenBytes, err := os.ReadFile(filepath.Join(dir, "connector", "token"))
	if err != nil {
		t.Fatal(err)
	}
	token := strings.TrimSpace(string(tokenBytes))

	req, _ := http.NewRequestWithContext(t.Context(), http.MethodGet, "http://"+address+sessionapi.ACPFiguresPath+"fig_cli_1", nil)
	req.Header.Set("Authorization", "Bearer "+token)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("figure request failed: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !bytes.Equal(body, []byte(`{"ok":true}`)) {
		t.Fatalf("unexpected figure response: status=%d body=%q", resp.StatusCode, body)
	}

	cancel()
	select {
	case code := <-done:
		if code != 0 {
			t.Fatalf("exit code = %d, want 0", code)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("connector did not stop")
	}
}
