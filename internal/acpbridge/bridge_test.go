package acpbridge

import (
	"bufio"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

const helperEnvVar = "MEKUGI_ACP_BRIDGE_TEST_HELPER"

// TestHelperProcess runs as a fake stdio ACP server when invoked by tests.
func TestHelperProcess(t *testing.T) {
	if os.Getenv(helperEnvVar) != "1" {
		return
	}
	runFakeACPServer()
	os.Exit(0)
}

func runFakeACPServer() {
	var writeMu sync.Mutex
	writeJSON := func(v any) {
		data, err := json.Marshal(v)
		if err != nil {
			return
		}
		writeMu.Lock()
		defer writeMu.Unlock()
		_, _ = os.Stdout.Write(append(data, '\n'))
	}

	var (
		mu             sync.Mutex
		holdReleaseCh  = make(map[string]chan string)
		permResponseCh = make(map[string]chan jsontext.Value)
		sessionSeq     int
		authedMethod   string
		speechStopped  = make(chan struct{})
		speechDraft    bool
	)

	reader := bufio.NewReaderSize(os.Stdin, 4<<20)
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) > 0 {
			var msg rpcMessage
			if uErr := json.Unmarshal(line, &msg); uErr == nil {
				// Handle responses to agent-initiated requests (e.g. session/request_permission).
				if msg.Method == "" && len(msg.ID) > 0 {
					var idStr string
					if json.Unmarshal(msg.ID, &idStr) == nil {
						mu.Lock()
						ch, ok := permResponseCh[idStr]
						if ok {
							delete(permResponseCh, idStr)
						}
						mu.Unlock()
						if ok {
							ch <- msg.Result
						}
					}
					continue
				}

				switch msg.Method {
				case "session/video":
					var params struct {
						SessionID string `json:"sessionId"`
						Path      string `json:"path"`
					}
					var clip []byte
					if json.Unmarshal(msg.Params, &params) == nil && params.SessionID == "owned" && params.Path == "gemini-video/123.mp4" {
						clip = []byte("\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom\x00\x00\x00\x08mdat")
					}
					result, _ := json.Marshal(map[string][]byte{"data": clip})
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: result})
				case "dictation/open":
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{"ready":true}`)})
				case "dictation/send":
					var batch struct {
						Audio [][]byte `json:"audio"`
						Stop  bool     `json:"stop"`
					}
					if json.Unmarshal(msg.Params, &batch) != nil {
						return
					}
					for _, frame := range batch.Audio {
						if len(frame) != 2 || frame[0] != 0 || frame[1] != 1 {
							return
						}
					}
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{}`)})
					if batch.Stop {
						close(speechStopped)
					}
				case "dictation/read":
					if !speechDraft {
						speechDraft = true
						writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{"text":"hi"}`)})
					} else {
						go func(id jsontext.Value) {
							<-speechStopped
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: id, Result: jsontext.Value(`{"text":"Hi.","done":true}`)})
						}(msg.ID)
					}
				case "dictation/close":
				case "initialize":
					var p acpInitializeParams
					_ = json.Unmarshal(msg.Params, &p)
					if p.ProtocolVersion != 1 || p.ClientCapabilities.Terminal || p.ClientCapabilities.FS.ReadTextFile || p.ClientCapabilities.FS.WriteTextFile {
						writeJSON(&rpcMessage{
							JSONRPC: "2.0",
							ID:      msg.ID,
							Error:   &rpcError{Code: -32602, Message: "unexpected client capabilities"},
						})
						continue
					}
					res, _ := json.Marshal(&struct {
						ProtocolVersion   int `json:"protocolVersion"`
						AgentInfo         any `json:"agentInfo"`
						AgentCapabilities any `json:"agentCapabilities"`
						AuthMethods       any `json:"authMethods"`
					}{
						ProtocolVersion: 1,
						AgentInfo: map[string]any{
							"name":    "fake-acp",
							"version": "0.1.0",
						},
						AgentCapabilities: map[string]any{
							"loadSession":     true,
							"mcpCapabilities": map[string]any{"http": true},
						},
						AuthMethods: []map[string]any{
							{"id": "oauth-personal", "name": "OAuth"},
						},
					})
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})

				case "authenticate":
					var p struct {
						MethodID string `json:"methodId"`
					}
					_ = json.Unmarshal(msg.Params, &p)
					if p.MethodID == "gemini-cookies" {
						writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{
							"authenticated":true,"accounts":[{"id":"demo","connected":true,"usage":{"weekly":{"remainingPercent":75}}}]
						}`)})
						continue
					}
					if p.MethodID != "oauth-personal" {
						writeJSON(&rpcMessage{
							JSONRPC: "2.0",
							ID:      msg.ID,
							Error:   &rpcError{Code: -32001, Message: "unsupported auth method"},
						})
						continue
					}
					mu.Lock()
					authedMethod = p.MethodID
					mu.Unlock()
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{}`)})

				case "session/resolve":
					res := msg.Params
					if extractSessionID(res, "") == "c_known" {
						res = jsontext.Value(`{"sessionId":"gemini-draft:known"}`)
					}
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})

				case "session/list":
					mu.Lock()
					am := authedMethod
					mu.Unlock()
					res, _ := json.Marshal(&struct {
						Sessions     []map[string]any `json:"sessions"`
						AuthedMethod string           `json:"authedMethod"`
					}{
						Sessions: []map[string]any{
							{"sessionId": "existing-1", "title": "Existing Session"},
						},
						AuthedMethod: am,
					})
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})

				case "session/new", "session/fork":
					mu.Lock()
					sessionSeq++
					sid := fmt.Sprintf("sess-%d", sessionSeq)
					if msg.Method == "session/fork" {
						sid = "snapshot-paginated"
					}
					mu.Unlock()
					res, _ := json.Marshal(&struct {
						SessionID    string         `json:"sessionId"`
						EchoParams   jsontext.Value `json:"echoParams"`
						EnvFactsFlag string         `json:"envFactsFlag"`
					}{
						SessionID:    sid,
						EchoParams:   msg.Params,
						EnvFactsFlag: os.Getenv(agyEnvironmentFactsEnv),
					})
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})

				case "session/load":
					var p struct {
						SessionID string `json:"sessionId"`
					}
					_ = json.Unmarshal(msg.Params, &p)
					if p.SessionID == "snapshot-paginated" {
						for i := range 50 {
							updType := "user_message_chunk"
							if i%2 == 1 {
								updType = "agent_message_chunk"
							}
							params, _ := json.Marshal(&struct {
								SessionID string         `json:"sessionId"`
								Update    map[string]any `json:"update"`
							}{
								SessionID: p.SessionID,
								Update: map[string]any{
									"sessionUpdate": updType,
									"content":       map[string]any{"type": "text", "text": fmt.Sprintf("msg-%d", i)},
								},
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: params})
						}
						toolParams, _ := json.Marshal(&struct {
							SessionID string         `json:"sessionId"`
							Update    map[string]any `json:"update"`
						}{
							SessionID: p.SessionID,
							Update: map[string]any{
								"sessionUpdate": "tool_call",
								"toolCallId":    "tc-rec-1",
								"name":          "call_mcp_tool",
								"status":        "completed",
								"rawInput": map[string]any{
									"ServerName": "mekugi-code-mode",
									"ToolName":   "exec",
									"Arguments":  map[string]any{"code": `fs.readFile("README.md");`},
								},
								"rawOutput": "Wall time: 0.0100 seconds\nScript completed",
							},
						})
						writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: toolParams})
						res, _ := json.Marshal(map[string]any{
							"loaded": true,
							"modes": map[string]any{
								"currentModeId": "default",
								"availableModes": []map[string]any{
									{"id": "default", "name": "Default", "description": "Ask before edits and commands."},
								},
							},
							"models": map[string]any{
								"currentModelId": "gemini-4-neon-high",
							},
						})
						writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})
						continue
					}
					if strings.HasPrefix(p.SessionID, "usage-replay-") {
						usageParams, _ := json.Marshal(&struct {
							SessionID string         `json:"sessionId"`
							Update    map[string]any `json:"update"`
						}{
							SessionID: p.SessionID,
							Update: map[string]any{
								"sessionUpdate": "usage_update",
								"used":          110000,
								"size":          1000000,
							},
						})
						writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: usageParams})
						res, _ := json.Marshal(map[string]any{
							"loaded": true,
							"models": map[string]any{
								"currentModelId": "gemini-4-neon-high",
							},
						})
						writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})
						continue
					}
					if p.SessionID == "gemini-draft:hold-load" {
						req := msg
						ch := make(chan string, 1)
						mu.Lock()
						holdReleaseCh[p.SessionID] = ch
						mu.Unlock()
						go func() {
							<-ch
							res, _ := json.Marshal(&struct {
								Loaded     bool           `json:"loaded"`
								EchoParams jsontext.Value `json:"echoParams"`
							}{
								Loaded:     true,
								EchoParams: req.Params,
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: res})
						}()
						continue
					}
					if p.SessionID == "gemini-reply" {
						writeJSON(&rpcMessage{
							JSONRPC: "2.0", Method: "session/update",
							Params: jsontext.Value(`{"sessionId":"gemini-reply","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Finished."}}}`),
						})
					}
					if p.SessionID == "burst-1200" {
						for i := range 1200 {
							params, _ := json.Marshal(&struct {
								SessionID string         `json:"sessionId"`
								Update    map[string]any `json:"update"`
							}{
								SessionID: p.SessionID,
								Update: map[string]any{
									"sessionUpdate": "agent_message_chunk",
									"content":       map[string]any{"type": "text", "text": fmt.Sprintf("chunk-%d\n", i)},
								},
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: params})
						}
					}
					res, _ := json.Marshal(&struct {
						Loaded     bool           `json:"loaded"`
						EchoParams jsontext.Value `json:"echoParams"`
					}{
						Loaded:     true,
						EchoParams: msg.Params,
					})
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: res})

				case "session/set_mode":
					var p struct {
						SessionID string `json:"sessionId"`
						ModeID    string `json:"modeId"`
					}
					_ = json.Unmarshal(msg.Params, &p)
					mu.Lock()
					ch := holdReleaseCh[p.SessionID]
					delete(holdReleaseCh, p.SessionID)
					mu.Unlock()
					if ch != nil {
						ch <- p.ModeID
					}
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{}`)})

				case "session/cancel":
					var p struct {
						SessionID string `json:"sessionId"`
					}
					_ = json.Unmarshal(msg.Params, &p)
					mu.Lock()
					ch := holdReleaseCh[p.SessionID]
					delete(holdReleaseCh, p.SessionID)
					mu.Unlock()
					if ch != nil {
						ch <- "cancelled"
					}

				case "session/close":
					writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Result: jsontext.Value(`{}`)})

				case "session/prompt":
					if strings.Contains(string(msg.Params), `"followUpSource":`) {
						writeJSON(&rpcMessage{JSONRPC: "2.0", ID: msg.ID, Error: &rpcError{Code: -32602, Message: "bridge source leaked to provider"}})
						continue
					}
					go func(req rpcMessage) {
						var p struct {
							SessionID string `json:"sessionId"`
							Prompt    []struct {
								Type string `json:"type"`
								Text string `json:"text"`
							} `json:"prompt"`
						}
						_ = json.Unmarshal(req.Params, &p)
						text := ""
						if len(p.Prompt) > 0 {
							text = p.Prompt[0].Text
						}

						emitUpdate := func(chunk string) {
							params, _ := json.Marshal(&struct {
								SessionID string         `json:"sessionId"`
								Update    map[string]any `json:"update"`
							}{
								SessionID: p.SessionID,
								Update: map[string]any{
									"sessionUpdate": "agent_message_chunk",
									"content":       map[string]any{"type": "text", "text": chunk},
								},
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: params})
						}

						switch text {
						case "crash":
							os.Exit(1)

						case "stream":
							emitUpdate("chunk-1")
							emitUpdate("chunk-2")
							emitUpdate("chunk-3")
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: jsontext.Value(`{"stopReason":"end_turn"}`)})

						case "usage":
							usageParams, _ := json.Marshal(&struct {
								SessionID string         `json:"sessionId"`
								Update    map[string]any `json:"update"`
							}{
								SessionID: p.SessionID,
								Update: map[string]any{
									"sessionUpdate": "usage_update",
									"used":          120000,
									"size":          1000000,
								},
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", Method: "session/update", Params: usageParams})
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: jsontext.Value(`{"stopReason":"end_turn"}`)})

						case "hold":
							ch := make(chan string, 1)
							mu.Lock()
							holdReleaseCh[p.SessionID] = ch
							mu.Unlock()

							emitUpdate("before-disconnect")
							signal := <-ch
							if signal == "cancelled" {
								writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: jsontext.Value(`{"stopReason":"cancelled"}`)})
								return
							}
							emitUpdate("after-reconnect")
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: jsontext.Value(`{"stopReason":"end_turn"}`)})

						case "ask-permission":
							permID := "agent-perm-1"
							ch := make(chan jsontext.Value, 1)
							mu.Lock()
							permResponseCh[permID] = ch
							mu.Unlock()

							permParams, _ := json.Marshal(&struct {
								SessionID string           `json:"sessionId"`
								ToolCall  map[string]any   `json:"toolCall"`
								Options   []map[string]any `json:"options"`
							}{
								SessionID: p.SessionID,
								ToolCall:  map[string]any{"toolCallId": "tc-1", "title": "Run shell"},
								Options: []map[string]any{
									{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
									{"optionId": "reject_once", "name": "Reject", "kind": "reject_once"},
								},
							})
							writeJSON(&rpcMessage{
								JSONRPC: "2.0",
								ID:      jsontext.Value(`"` + permID + `"`),
								Method:  "session/request_permission",
								Params:  permParams,
							})

							outcomeRes := <-ch
							emitUpdate("permission-handled")
							finalRes, _ := json.Marshal(&struct {
								StopReason       string         `json:"stopReason"`
								PermissionResult jsontext.Value `json:"permissionResult"`
							}{
								StopReason:       "end_turn",
								PermissionResult: outcomeRes,
							})
							writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: finalRes})
							default:
								emitUpdate("echo:" + text)
								writeJSON(&rpcMessage{JSONRPC: "2.0", ID: req.ID, Result: jsontext.Value(`{"stopReason":"end_turn"}`)})
						}
					}(msg)
				}
			}
		}
		if err != nil {
			if err == io.EOF {
				return
			}
			return
		}
	}
}

func TestGeminiRawLinkResolvesBeforeSnapshotAndAttach(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	client := connectBridgeWS(t, b)
	for _, sid := range []string{"c_known", "gemini-draft:known", "c_external"} {
		params := map[string]string{"agentId": "gemini", "sessionId": sid}
		resp := client.call("bridge/session/snapshot", params)
		want := "gemini-draft:known"
		if sid == "c_external" {
			want = sid
		}
		if extractSessionID(resp.Result, "") != want {
			t.Fatalf("snapshot %q: %s, %+v", sid, resp.Result, resp.Error)
		}
		if resp = client.call("bridge/session/attach", params); resp.Error != nil {
			t.Fatal(resp.Error)
		}
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if len(b.sessions) != 2 || b.sessions[sessionKey{"gemini", "c_known"}] != nil {
		t.Fatal("raw link registered an independent session")
	}
}

func TestGeminiFollowUpSourceSurvivesIdenticalIdleReload(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	params := map[string]string{"agentId": "gemini", "sessionId": "gemini-reply"}
	snapshot := func() string {
		t.Helper()
		resp := connectBridgeWS(t, b).call("bridge/session/snapshot", params)
		var snap sessionSnapshotResult
		if json.Unmarshal(resp.Result, &snap) != nil || snap.FollowUpSource == "" {
			t.Fatalf("missing replayed reply source: %s, %+v", resp.Result, resp.Error)
		}
		return snap.FollowUpSource
	}
	first := snapshot()
	if snapshot() != first {
		t.Fatal("a second idle attachment invalidated the same reply")
	}
}

func TestFollowUpPromptAdmission(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()
	first, second := connectBridgeWS(t, b), connectBridgeWS(t, b)
	newSession := first.call("session/new", map[string]string{"agentId": "agy"})
	var key struct {
		SessionID string `json:"sessionId"`
	}
	if json.Unmarshal(newSession.Result, &key) != nil || key.SessionID == "" {
		t.Fatalf("session/new: %+v", newSession)
	}
	params := map[string]any{"agentId": "agy", "sessionId": key.SessionID}
	snapshot := func() sessionSnapshotResult {
		t.Helper()
		resp := second.call("bridge/session/snapshot", params)
		var snap sessionSnapshotResult
		if err := json.Unmarshal(resp.Result, &snap); err != nil {
			t.Fatalf("snapshot: %v (%+v)", err, resp.Error)
		}
		return snap
	}
	waitForReply := func() string {
		t.Helper()
		for {
			msg := first.nextMsg()
			if msg.Method != "bridge/session/turn/ended" {
				continue
			}
			var ended struct {
				Source string `json:"followUpSource"`
			}
			if json.Unmarshal(msg.Params, &ended) != nil || ended.Source == "" {
				t.Fatalf("missing live reply ID: %s", msg.Params)
			}
			return ended.Source
		}
	}
	prompt := map[string]any{"agentId": "agy", "sessionId": key.SessionID,
		"prompt": []map[string]string{{"type": "text", "text": "hello"}}}
	if res := first.call("session/prompt", prompt); res.Error != nil {
		t.Fatal(res.Error)
	}
	source := waitForReply()
	if snap := snapshot(); snap.FollowUpSource != source || len(snap.Items) != 2 {
		t.Fatalf("reattached snapshot differs: %+v", snap)
	}
	reject := func(reason string, code int) {
		t.Helper()
		if res := second.call("session/prompt", prompt); res.Error == nil || res.Error.Code != code {
			t.Fatalf("%s: unexpected response %+v", reason, res)
		}
	}
	prompt["followUpSource"] = ""
	reject("empty source", -32602)
	prompt["followUpSource"] = source
	b.mu.Lock()
	sess := b.sessions[sessionKey{agentID: "agy", sessionID: key.SessionID}]
	sess.pendingPerms["pending"] = &pendingPermission{}
	b.mu.Unlock()
	reject("permission pending", -32000)
	b.mu.Lock()
	delete(sess.pendingPerms, "pending")
	b.mu.Unlock()

	// Hold the accepted request in the provider while the other browser
	// selects a different action from the same reply.
	prompt["prompt"] = []map[string]string{{"type": "text", "text": "hold"}}
	first.send("session/prompt", prompt)
	for {
		msg := first.nextMsg()
		if msg.Error != nil {
			t.Fatal(msg.Error)
		}
		if msg.Method == "session/update" && strings.Contains(string(msg.Params), "before-disconnect") {
			break
		}
	}
	prompt["prompt"] = []map[string]string{{"type": "text", "text": "duplicate"}}
	reject("already running", -32000)
	if res := second.call("session/set_mode", map[string]string{"agentId": "agy", "sessionId": key.SessionID, "modeId": "release"}); res.Error != nil {
		t.Fatal(res.Error)
	}
	next := waitForReply()
	reject("old source after completion", -32000)
	if snap := snapshot(); next == source || snap.FollowUpSource != next || len(snap.Items) != 4 || snap.Items[2].Text != "hold" {
		t.Fatalf("unexpected follow-up history: %+v", snap)
	}
}

func helperAgentConfig(t *testing.T, id, kind string) AgentConfig {
	t.Helper()
	autoReview := true
	return AgentConfig{
		ID:             id,
		Label:          "Fake " + id,
		Kind:           kind,
		Command:        os.Args[0],
		Env:            map[string]string{helperEnvVar: "1"},
		Args:           []string{"-test.run=^TestHelperProcess$"},
		DefaultCwd:     t.TempDir(),
		AutoAuthMethod: "oauth-personal",
		MCPServers: []MCPServerConfig{{
			Name:    "mekugi-devbox",
			Type:    "http",
			URL:     "http://127.0.0.1:9999/mcp",
			Headers: []HTTPHeader{{Name: "Authorization", Value: "Bearer secret-mcp"}},
		}},
		SystemPromptAppend: "Use mekugi-mcp exec cells and ui tagged template.",
		AutoReview:         &autoReview,
	}
}

type testWSClient struct {
	t        *testing.T
	conn     *websocket.Conn
	msgs     chan rpcMessage
	buffered []rpcMessage
	done     chan struct{}
	seq      int
}

func connectBridgeWS(t *testing.T, b *Bridge) *testWSClient {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, &websocket.AcceptOptions{
			Subprotocols:       []string{controlapi.ACPSubprotocol},
			InsecureSkipVerify: true,
		})
		if err != nil {
			return
		}
		defer conn.CloseNow()
		conn.SetReadLimit(controlapi.RPCMessageLimit)
		b.ServeWS(r.Context(), conn)
	}))
	t.Cleanup(srv.Close)

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(srv.URL, "http"), &websocket.DialOptions{
		Subprotocols: []string{controlapi.ACPSubprotocol},
	})
	if err != nil {
		t.Fatalf("dial bridge ws: %v", err)
	}
	c := &testWSClient{
		t:    t,
		conn: conn,
		msgs: make(chan rpcMessage, 64),
		done: make(chan struct{}),
	}
	go func() {
		defer close(c.done)
		for {
			_, data, err := conn.Read(t.Context())
			if err != nil {
				return
			}
			var msg rpcMessage
			if json.Unmarshal(data, &msg) == nil {
				c.msgs <- msg
			}
		}
	}()
	t.Cleanup(func() {
		_ = conn.CloseNow()
		<-c.done
	})
	return c
}

func (c *testWSClient) send(method string, params any) string {
	c.t.Helper()
	c.seq++
	id := fmt.Sprintf("req-%d", c.seq)
	var rawParams jsontext.Value
	if params != nil {
		var err error
		rawParams, err = json.Marshal(params)
		if err != nil {
			c.t.Fatalf("marshal params: %v", err)
		}
	}
	data, err := json.Marshal(&rpcMessage{
		JSONRPC: "2.0",
		ID:      jsontext.Value(`"` + id + `"`),
		Method:  method,
		Params:  rawParams,
	})
	if err != nil {
		c.t.Fatalf("marshal request: %v", err)
	}
	ctx, cancel := context.WithTimeout(c.t.Context(), 5*time.Second)
	defer cancel()
	if err := c.conn.Write(ctx, websocket.MessageText, data); err != nil {
		c.t.Fatalf("write ws request %s: %v", method, err)
	}
	return id
}

func (c *testWSClient) nextMsg() rpcMessage {
	c.t.Helper()
	if len(c.buffered) > 0 {
		msg := c.buffered[0]
		c.buffered = c.buffered[1:]
		return msg
	}
	select {
	case msg := <-c.msgs:
		return msg
	case <-time.After(5 * time.Second):
		c.t.Fatal("timed out waiting for websocket message")
		return rpcMessage{}
	}
}

func (c *testWSClient) call(method string, params any) rpcMessage {
	c.t.Helper()
	id := c.send(method, params)
	wantID := `"` + id + `"`
	var skipped []rpcMessage
	for {
		msg := c.nextMsg()
		if string(msg.ID) == wantID {
			if len(skipped) > 0 {
				c.buffered = append(skipped, c.buffered...)
			}
			return msg
		}
		skipped = append(skipped, msg)
	}
}

func (c *testWSClient) close() {
	_ = c.conn.CloseNow()
	<-c.done
}

func TestInitializeAuthAndAgentsList(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	resp := client.call("bridge/agents/list", map[string]any{})
	if resp.Error != nil {
		t.Fatalf("bridge/agents/list error: %+v", resp.Error)
	}
	var out struct {
		Agents []AgentInfo `json:"agents"`
	}
	if err := json.Unmarshal(resp.Result, &out); err != nil {
		t.Fatalf("unmarshal agents list: %v", err)
	}
	if len(out.Agents) != 1 {
		t.Fatalf("agents count = %d, want 1", len(out.Agents))
	}
	ag := out.Agents[0]
	if ag.ID != "agy" || ag.Kind != "agy" || !ag.Ready || ag.Error != "" {
		t.Fatalf("unexpected agent info: %+v", ag)
	}
	if len(ag.AgentInfo) == 0 || len(ag.AgentCapabilities) == 0 || len(ag.AuthMethods) == 0 {
		t.Fatalf("missing agent metadata: %+v", ag)
	}

	// Verify AgyDefaultConfig helper fields.
	def := AgyDefaultConfig("/tmp/ws", "https://mcp.example/mcp", "tok-123")
	if def.ID != "agy" || def.Label != "Antigravity" || def.Kind != "agy" || def.Command != "agy" {
		t.Fatalf("unexpected AgyDefaultConfig identity: %+v", def)
	}
	if !slices.Contains(def.Args, "--process-per-session") || !slices.Contains(def.Args, "--include-default-customizations=false") {
		t.Fatalf("unexpected AgyDefaultConfig args: %v", def.Args)
	}
	if def.AutoAuthMethod != "oauth-personal" || def.AutoReview == nil || !*def.AutoReview {
		t.Fatalf("unexpected AgyDefaultConfig auth/review: %+v", def)
	}
	if len(def.MCPServers) != 1 || def.MCPServers[0].Name != "mekugi-code-mode" || def.MCPServers[0].URL != "https://mcp.example/mcp" ||
		len(def.MCPServers[0].Headers) != 1 || def.MCPServers[0].Headers[0].Value != "Bearer tok-123" {
		t.Fatalf("unexpected AgyDefaultConfig mcpServers: %+v", def.MCPServers)
	}
	if !slices.Contains(def.Args, "--agent") {
		if !strings.Contains(def.SystemPromptAppend, "`ui` tagged template") || !strings.Contains(def.SystemPromptAppend, "mekugi:figure/") {
			t.Fatalf("unexpected fallback AgyDefaultConfig systemPromptAppend: %q", def.SystemPromptAppend)
		}
	} else if def.SystemPromptAppend != "" {
		t.Fatalf("expected empty SystemPromptAppend when embedded --agent mekugi is active, got %q", def.SystemPromptAppend)
	}
}

func TestGeminiAuthBroadcastsStatusAndUsage(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	observer := connectBridgeWS(t, b)
	observer.call("bridge/agents/list", map[string]any{})
	for _, method := range []string{"gemini-cookies", "expired"} {
		wantReady := method == "gemini-cookies"
		reply := client.call("authenticate", map[string]any{"agentId": "gemini", "methodId": method})
		if (reply.Error == nil) != wantReady {
			t.Fatalf("%s: unexpected reply: %+v", method, reply)
		}
		var status struct {
			Agent AgentInfo `json:"agent"`
		}
		msg := observer.nextMsg()
		if msg.Method != "bridge/agent/status" || json.Unmarshal(msg.Params, &status) != nil ||
			status.Agent.ID != "gemini" || status.Agent.Ready != wantReady || (status.Agent.Error == "") != wantReady {
			t.Fatalf("%s: unexpected agent status: %+v", method, msg)
		}
		var usage AgentQuotaSnapshot
		msg = observer.nextMsg()
		if msg.Method != "bridge/agent/usage" || json.Unmarshal(msg.Params, &usage) != nil ||
			usage.AgentID != "gemini" || usage.Groups == nil || (len(usage.Groups) > 0) != wantReady {
			t.Fatalf("%s: unexpected usage: %+v", method, msg)
		}
	}
}

func TestSessionListNewLoadAndPromptStreaming(t *testing.T) {
	envBin := writeFakeEnvironmentFactsBin(t, `
cat <<'EOF'
<environment_facts>
  <platform>linux</platform>
  <git_repository status="absent" />
</environment_facts>
EOF
`)
	b, err := New(Config{
		Agents:              []AgentConfig{helperAgentConfig(t, "agy", "agy")},
		EnvironmentFactsBin: envBin,
	})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)

	// session/list
	listResp := client.call("session/list", map[string]any{"agentId": "agy"})
	if listResp.Error != nil {
		t.Fatalf("session/list error: %+v", listResp.Error)
	}
	var listOut struct {
		Sessions     []map[string]any `json:"sessions"`
		AuthedMethod string           `json:"authedMethod"`
	}
	if err := json.Unmarshal(listResp.Result, &listOut); err != nil {
		t.Fatalf("unmarshal session/list: %v", err)
	}
	if len(listOut.Sessions) != 1 || listOut.AuthedMethod != "oauth-personal" {
		t.Fatalf("unexpected session/list result: %+v", listOut)
	}

	// session/new verifying mcpServers + _meta.antigravity injection and agentId stripping
	newResp := client.call("session/new", map[string]any{
		"agentId": "agy",
		"mcpServers": []map[string]any{
			{"name": "custom-mcp", "type": "http", "url": "http://127.0.0.1:8888/mcp"},
		},
	})
	if newResp.Error != nil {
		t.Fatalf("session/new error: %+v", newResp.Error)
	}
	var newOut struct {
		SessionID    string `json:"sessionId"`
		EnvFactsFlag string `json:"envFactsFlag"`
		EchoParams   struct {
			AgentID    string            `json:"agentId"`
			Cwd        string            `json:"cwd"`
			MCPServers []MCPServerConfig `json:"mcpServers"`
			Meta       struct {
				Antigravity struct {
					SystemPrompt struct {
						Append string `json:"append"`
					} `json:"systemPrompt"`
					AutoReview *bool `json:"autoReview"`
				} `json:"antigravity"`
			} `json:"_meta"`
		} `json:"echoParams"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}
	if newOut.SessionID == "" {
		t.Fatal("missing sessionId from session/new")
	}
	if newOut.EchoParams.AgentID != "" {
		t.Fatalf("agentId was not stripped: %q", newOut.EchoParams.AgentID)
	}
	if newOut.EchoParams.Cwd == "" {
		t.Fatal("expected defaultCwd to be populated")
	}
	if len(newOut.EchoParams.MCPServers) != 2 || newOut.EchoParams.MCPServers[0].Name != "custom-mcp" || newOut.EchoParams.MCPServers[1].Name != "mekugi-devbox" {
		t.Fatalf("unexpected merged mcpServers: %+v", newOut.EchoParams.MCPServers)
	}
	appendText := newOut.EchoParams.Meta.Antigravity.SystemPrompt.Append
	if !strings.HasPrefix(appendText, "Use mekugi-mcp exec cells and ui tagged template.\n\n<environment_facts>\n") ||
		!strings.Contains(appendText, "<git_repository status=\"absent\" />") ||
		!strings.HasSuffix(appendText, "\n</environment_facts>") {
		t.Fatalf("unexpected systemPrompt.append: %q", appendText)
	}
	if newOut.EnvFactsFlag != "1" {
		t.Fatalf("expected %s=1 in agy process env, got %q", agyEnvironmentFactsEnv, newOut.EnvFactsFlag)
	}
	if newOut.EchoParams.Meta.Antigravity.AutoReview == nil || !*newOut.EchoParams.Meta.Antigravity.AutoReview {
		t.Fatalf("expected autoReview=true, got %+v", newOut.EchoParams.Meta.Antigravity.AutoReview)
	}

	fork := client.call("session/fork", map[string]any{"agentId": "agy", "sessionId": newOut.SessionID})
	var branch struct {
		SessionID  string `json:"sessionId"`
		EchoParams struct {
			Parent     string            `json:"sessionId"`
			MCPServers []MCPServerConfig `json:"mcpServers"`
		} `json:"echoParams"`
	}
	if fork.Error != nil || json.Unmarshal(fork.Result, &branch) != nil || branch.EchoParams.Parent != newOut.SessionID ||
		len(branch.EchoParams.MCPServers) != 1 || branch.EchoParams.MCPServers[0].Name != "mekugi-devbox" {
		t.Fatalf("fork lost parent or configured tools: %s, %+v", fork.Result, fork.Error)
	}
	snapshot := client.call("bridge/session/snapshot", map[string]any{"agentId": "agy", "sessionId": branch.SessionID})
	var history sessionSnapshotResult
	if snapshot.Error != nil || json.Unmarshal(snapshot.Result, &history) != nil || len(history.Items) == 0 {
		t.Fatalf("fork missing inherited history: %s, %+v", snapshot.Result, snapshot.Error)
	}

	// session/load also merges mcpServers and _meta.antigravity
	loadResp := client.call("session/load", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"cwd":       "/tmp",
	})
	if loadResp.Error != nil {
		t.Fatalf("session/load error: %+v", loadResp.Error)
	}
	var loadOut struct {
		Loaded     bool `json:"loaded"`
		EchoParams struct {
			MCPServers []MCPServerConfig `json:"mcpServers"`
			Meta       struct {
				Antigravity struct {
					SystemPrompt struct {
						Append string `json:"append"`
					} `json:"systemPrompt"`
					AutoReview *bool `json:"autoReview"`
				} `json:"antigravity"`
			} `json:"_meta"`
		} `json:"echoParams"`
	}
	if err := json.Unmarshal(loadResp.Result, &loadOut); err != nil {
		t.Fatalf("unmarshal session/load: %v", err)
	}
	if !loadOut.Loaded || len(loadOut.EchoParams.MCPServers) != 1 || loadOut.EchoParams.MCPServers[0].Name != "mekugi-devbox" ||
		loadOut.EchoParams.Meta.Antigravity.AutoReview == nil || !*loadOut.EchoParams.Meta.Antigravity.AutoReview {
		t.Fatalf("unexpected session/load merge: %+v", loadOut)
	}
	if strings.Contains(loadOut.EchoParams.Meta.Antigravity.SystemPrompt.Append, "<environment_facts>") {
		t.Fatalf("session/load should not inject environment_facts: %q", loadOut.EchoParams.Meta.Antigravity.SystemPrompt.Append)
	}

	// session/prompt streaming session/update notifications with agentId injected
	promptID := client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "stream"}},
	})

	var chunks []string
	var finalResult rpcMessage
	for finalResult.ID == nil {
		msg := client.nextMsg()
		if msg.Method == "session/update" {
			var p struct {
				AgentID   string `json:"agentId"`
				SessionID string `json:"sessionId"`
				Update    struct {
					Content struct {
						Text string `json:"text"`
					} `json:"content"`
				} `json:"update"`
			}
			if err := json.Unmarshal(msg.Params, &p); err != nil {
				t.Fatalf("unmarshal session/update: %v", err)
			}
			if p.AgentID != "agy" || p.SessionID != newOut.SessionID {
				t.Fatalf("unexpected update routing: %+v", p)
			}
			chunks = append(chunks, p.Update.Content.Text)
			continue
		}
		if string(msg.ID) == `"`+promptID+`"` {
			finalResult = msg
		}
	}
	if !slices.Equal(chunks, []string{"chunk-1", "chunk-2", "chunk-3"}) {
		t.Fatalf("streamed chunks = %v, want [chunk-1 chunk-2 chunk-3]", chunks)
	}
	if finalResult.Error != nil || !strings.Contains(string(finalResult.Result), `"end_turn"`) {
		t.Fatalf("unexpected prompt result: %+v", finalResult)
	}
}

func TestReconnectReplayDuringActiveTurn(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client1 := connectBridgeWS(t, b)
	newResp := client1.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn on client1 and wait for the initial streaming update.
	client1.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	firstUpdate := client1.nextMsg()
	if firstUpdate.Method != "session/update" || !strings.Contains(string(firstUpdate.Params), "before-disconnect") {
		t.Fatalf("expected before-disconnect update, got %+v", firstUpdate)
	}

	// Disconnect client1 mid-turn; the agent turn must remain alive on the server.
	client1.close()

	// Reconnect as client2 and attach to the session.
	client2 := connectBridgeWS(t, b)
	attachResp := client2.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if attachResp.Error != nil {
		t.Fatalf("bridge/session/attach error: %+v", attachResp.Error)
	}
	var attachOut struct {
		Attached           bool                       `json:"attached"`
		ActiveTurn         bool                       `json:"activeTurn"`
		BufferedUpdates    []jsontext.Value           `json:"bufferedUpdates"`
		PendingPermissions []PermissionRequestPayload `json:"pendingPermissions"`
	}
	if err := json.Unmarshal(attachResp.Result, &attachOut); err != nil {
		t.Fatalf("unmarshal attach: %v", err)
	}
	if !attachOut.Attached || !attachOut.ActiveTurn {
		t.Fatalf("expected attached=true activeTurn=true, got %+v", attachOut)
	}
	if len(attachOut.BufferedUpdates) != 1 || !strings.Contains(string(attachOut.BufferedUpdates[0]), "before-disconnect") ||
		!strings.Contains(string(attachOut.BufferedUpdates[0]), `"agentId":"agy"`) {
		t.Fatalf("unexpected bufferedUpdates: %s", attachOut.BufferedUpdates)
	}

	// Release the held turn; client2 must receive the live after-reconnect update.
	relResp := client2.call("session/set_mode", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"modeId":    "release",
	})
	if relResp.Error != nil {
		t.Fatalf("session/set_mode error: %+v", relResp.Error)
	}

	var gotAfter, gotTurnEnded bool
	for range 10 {
		msg := client2.nextMsg()
		if msg.Method == "session/update" && strings.Contains(string(msg.Params), "after-reconnect") {
			gotAfter = true
		}
		if msg.Method == "bridge/session/turn/ended" && strings.Contains(string(msg.Params), "end_turn") {
			gotTurnEnded = true
		}
		if gotAfter && gotTurnEnded {
			break
		}
	}
	if !gotAfter {
		t.Fatal("did not receive after-reconnect update on attached client")
	}
	if !gotTurnEnded {
		t.Fatal("did not receive bridge/session/turn/ended on reconnected client after prompt finished")
	}

	// Subsequent snapshot must report activeTurn=false and turnStartedAt=0.
	snapResp := client2.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if snapResp.Error != nil {
		t.Fatalf("snapshot error: %+v", snapResp.Error)
	}
	var snap sessionSnapshotResult
	if err := json.Unmarshal(snapResp.Result, &snap); err != nil {
		t.Fatalf("unmarshal snapshot: %v", err)
	}
	if snap.ActiveTurn || snap.TurnStartedAt != 0 {
		t.Fatalf("expected idle snapshot after turn ended, got activeTurn=%v turnStartedAt=%d", snap.ActiveTurn, snap.TurnStartedAt)
	}

	// Detach works cleanly.
	detachResp := client2.call("bridge/session/detach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if detachResp.Error != nil || !strings.Contains(string(detachResp.Result), `"detached":true`) {
		t.Fatalf("unexpected detach response: %+v", detachResp)
	}
}

func TestBidirectionalPermissionFlow(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client1 := connectBridgeWS(t, b)
	client2 := connectBridgeWS(t, b)

	newResp := client1.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Client 2 attaches to the same session.
	if resp := client2.call("bridge/session/attach", map[string]any{"agentId": "agy", "sessionId": newOut.SessionID}); resp.Error != nil {
		t.Fatalf("client2 attach error: %+v", resp.Error)
	}

	promptID := client1.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "ask-permission"}},
	})

	// Both client1 and client2 receive bridge/permission/request.
	req1 := client1.nextMsg()
	req2 := client2.nextMsg()
	if req1.Method != "bridge/permission/request" || req2.Method != "bridge/permission/request" {
		t.Fatalf("expected bridge/permission/request on both clients, got %q and %q", req1.Method, req2.Method)
	}
	var p1, p2 PermissionRequestPayload
	if err := json.Unmarshal(req1.Params, &p1); err != nil {
		t.Fatalf("unmarshal req1: %v", err)
	}
	if err := json.Unmarshal(req2.Params, &p2); err != nil {
		t.Fatalf("unmarshal req2: %v", err)
	}
	if p1.RequestID == "" || p1.RequestID != p2.RequestID || p1.AgentID != "agy" || p1.SessionID != newOut.SessionID {
		t.Fatalf("mismatched permission requests: %+v vs %+v", p1, p2)
	}

	// A 3rd reconnecting client sees the pending permission via bridge/session/attach.
	client3 := connectBridgeWS(t, b)
	attach3 := client3.call("bridge/session/attach", map[string]any{"agentId": "agy", "sessionId": newOut.SessionID})
	var attachOut struct {
		PendingPermissions []PermissionRequestPayload `json:"pendingPermissions"`
	}
	if err := json.Unmarshal(attach3.Result, &attachOut); err != nil {
		t.Fatalf("unmarshal client3 attach: %v", err)
	}
	if len(attachOut.PendingPermissions) != 1 || attachOut.PendingPermissions[0].RequestID != p1.RequestID {
		t.Fatalf("expected 1 pending permission on attach, got %+v", attachOut.PendingPermissions)
	}

	// Client 2 responds to the permission request.
	respID := client2.send("bridge/permission/respond", map[string]any{
		"requestId": p1.RequestID,
		"outcome":   map[string]any{"outcome": "selected", "optionId": "allow_once"},
	})

	// Verify client2 gets both bridge/permission/resolved and {ok: true}.
	var gotResolved2, gotOK2 bool
	for !(gotResolved2 && gotOK2) {
		msg := client2.nextMsg()
		if msg.Method == "bridge/permission/resolved" {
			var res permissionResolvedPayload
			_ = json.Unmarshal(msg.Params, &res)
			if res.RequestID == p1.RequestID && res.AgentID == "agy" && res.SessionID == newOut.SessionID {
				gotResolved2 = true
			}
		} else if string(msg.ID) == `"`+respID+`"` {
			if msg.Error != nil || !strings.Contains(string(msg.Result), `"ok":true`) {
				t.Fatalf("unexpected respond reply: %+v", msg)
			}
			gotOK2 = true
		}
	}

	// Verify client1 gets bridge/permission/resolved and the completed session/prompt result.
	var gotResolved1, gotPromptDone bool
	for !(gotResolved1 && gotPromptDone) {
		msg := client1.nextMsg()
		if msg.Method == "bridge/permission/resolved" {
			gotResolved1 = true
		} else if string(msg.ID) == `"`+promptID+`"` {
			if msg.Error != nil || !strings.Contains(string(msg.Result), `"allow_once"`) {
				t.Fatalf("unexpected prompt completion after permission: %+v", msg)
			}
			gotPromptDone = true
		}
	}

	// Second response to the already-resolved permission request must fail.
	dupResp := client1.call("bridge/permission/respond", map[string]any{
		"requestId": p1.RequestID,
		"outcome":   map[string]any{"outcome": "cancelled"},
	})
	if dupResp.Error == nil {
		t.Fatalf("expected error on duplicate permission response, got %+v", dupResp)
	}
}

func TestUnexpectedExitAndRespawn(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	newResp := client.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Trigger unexpected exit in the child process.
	crashResp := client.call("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "crash"}},
	})
	if crashResp.Error == nil {
		t.Fatalf("expected error when agent crashes, got %+v", crashResp)
	}

	// A subsequent request must cleanly respawn the agent and succeed.
	listResp := client.call("session/list", map[string]any{"agentId": "agy"})
	if listResp.Error != nil {
		t.Fatalf("session/list after respawn failed: %+v", listResp.Error)
	}
}

func TestServeFigureLocalUpstreamAndValidation(t *testing.T) {
	figDir := t.TempDir()
	localPayload := `{"type":"chart","title":"Local"}`
	if err := os.WriteFile(filepath.Join(figDir, "fig_local_1.json"), []byte(localPayload), 0o600); err != nil {
		t.Fatal(err)
	}

	upstreamPayload := `{"version":2,"type":"report","title":"Upstream","blocks":[{"type":"text","text":"Details"}]}`
	wantReport := `{"blocks":[{"type":"text","text":"Details"}],"title":"Upstream","type":"report","version":1}`
	upstreamSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer up-tok" {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		if r.URL.Path == "/figures/fig_remote_2" {
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(upstreamPayload))
			return
		}
		http.NotFound(w, r)
	}))
	defer upstreamSrv.Close()

	b, err := New(Config{
		FigureDir:           figDir,
		FigureUpstreamURL:   upstreamSrv.URL,
		FigureUpstreamToken: "up-tok",
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	// Local hit
	rec := httptest.NewRecorder()
	b.ServeFigure(rec, httptest.NewRequest(http.MethodGet, "/api/acp/figures/fig_local_1", nil), "fig_local_1")
	if rec.Code != http.StatusOK || rec.Body.String() != localPayload ||
		rec.Header().Get("Content-Type") != "application/json" ||
		rec.Header().Get("Cache-Control") != "private, max-age=60" {
		t.Fatalf("local figure mismatch: code=%d headers=%v body=%q", rec.Code, rec.Header(), rec.Body.String())
	}

	// Upstream fallback hit
	rec = httptest.NewRecorder()
	b.ServeFigure(rec, httptest.NewRequest(http.MethodGet, "/api/acp/figures/fig_remote_2", nil), "fig_remote_2")
	if rec.Code != http.StatusOK || rec.Body.String() != wantReport ||
		rec.Header().Get("Cache-Control") != "private, max-age=60" {
		t.Fatalf("upstream figure mismatch: code=%d body=%q", rec.Code, rec.Body.String())
	}

	// Not found
	rec = httptest.NewRecorder()
	b.ServeFigure(rec, httptest.NewRequest(http.MethodGet, "/api/acp/figures/missing_999", nil), "missing_999")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("missing figure status = %d, want 404", rec.Code)
	}

	// Invalid / traversal IDs
	for _, badID := range []string{"../etc/passwd", "ab", "foo/bar", "a..b", strings.Repeat("a", 65)} {
		rec = httptest.NewRecorder()
		b.ServeFigure(rec, httptest.NewRequest(http.MethodGet, "/api/acp/figures/x", nil), badID)
		if rec.Code != http.StatusBadRequest {
			t.Fatalf("badID %q status = %d, want 400", badID, rec.Code)
		}
	}
}

func TestFilesSearch(t *testing.T) {
	ws := t.TempDir()
	for _, rel := range []string{
		"README.md",
		"src/acp-projection.ts",
		"src/acp-stream.svelte.ts",
		"src/lib/Composer.svelte",
		".git/config",
		"node_modules/pkg/index.js",
	} {
		full := filepath.Join(ws, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte("x"), 0o600); err != nil {
			t.Fatal(err)
		}
	}

	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	resp := client.call("bridge/files/search", map[string]any{
		"cwd":   ws,
		"query": "acp",
	})
	if resp.Error != nil {
		t.Fatalf("bridge/files/search error: %+v", resp.Error)
	}
	var out struct {
		Paths []string `json:"paths"`
	}
	if err := json.Unmarshal(resp.Result, &out); err != nil {
		t.Fatalf("unmarshal search result: %v", err)
	}
	if !slices.Contains(out.Paths, "src/acp-projection.ts") || !slices.Contains(out.Paths, "src/acp-stream.svelte.ts") {
		t.Fatalf("expected acp files in search result, got %v", out.Paths)
	}

	allResp := client.call("bridge/files/search", map[string]any{
		"cwd":   ws,
		"query": "",
	})
	if allResp.Error != nil {
		t.Fatalf("empty query error: %+v", allResp.Error)
	}
	var allOut struct {
		Paths []string `json:"paths"`
	}
	if err := json.Unmarshal(allResp.Result, &allOut); err != nil {
		t.Fatal(err)
	}
	for _, p := range allOut.Paths {
		if strings.HasPrefix(p, ".git/") || strings.HasPrefix(p, "node_modules/") {
			t.Fatalf("skipped dir leaked into results: %v", allOut.Paths)
		}
	}

	badResp := client.call("bridge/files/search", map[string]any{
		"cwd":   "relative/path",
		"query": "readme",
	})
	if badResp.Error == nil {
		t.Fatalf("expected error for relative cwd, got result %s", badResp.Result)
	}
}

func TestSessionLoadLargeBurstAndTranscriptUsageFallback(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")
	const sessionID = "burst-1200"
	logDir := filepath.Join(fakeHome, ".gemini", "antigravity-cli", "brain", sessionID, ".system_generated", "logs")
	if err := os.MkdirAll(logDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(
		filepath.Join(logDir, "transcript.jsonl"),
		[]byte(`{"step_index":4,"type":"PLANNER_RESPONSE","input_tokens":5000,"cache_read_tokens":120000,"output_tokens":750}`+"\n"),
		0o600,
	); err != nil {
		t.Fatal(err)
	}

	cfg := helperAgentConfig(t, "agy", "agy")
	cfg.ContextWindow = 272000
	b, err := New(Config{Agents: []AgentConfig{cfg}})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	// Drain notifications concurrently into a slice while session/load runs.
	resp := client.call("session/load", map[string]any{
		"agentId":    "agy",
		"sessionId":  sessionID,
		"cwd":        "/tmp",
		"mcpServers": []any{},
	})
	if resp.Error != nil {
		t.Fatalf("session/load burst error: %+v", resp.Error)
	}

	var chunkCount int
	var gotUsage bool
	var gotUsed, gotSize int64
	for _, n := range client.buffered {
		if n.Method != "session/update" {
			continue
		}
		var p struct {
			Update struct {
				SessionUpdate string `json:"sessionUpdate"`
				Used          int64  `json:"used"`
				Size          int64  `json:"size"`
			} `json:"update"`
		}
		if json.Unmarshal(n.Params, &p) == nil {
			switch p.Update.SessionUpdate {
			case "agent_message_chunk":
				chunkCount++
			case "usage_update":
				gotUsage = true
				gotUsed = p.Update.Used
				gotSize = p.Update.Size
			}
		}
	}
	if chunkCount != 1200 {
		t.Fatalf("received %d agent_message_chunk updates, want 1200", chunkCount)
	}
	// External loaded session (not started by this bridge) uses actual 1M model window.
	if !gotUsage || gotUsed != 125750 || gotSize != defaultAgyContextWindow {
		t.Fatalf("usage fallback = (%v, used=%d, size=%d), want (true, 125750, %d)", gotUsage, gotUsed, gotSize, defaultAgyContextWindow)
	}
}

func TestSessionSnapshotPaginationAndReceiptEnrichment(t *testing.T) {
	fakeHome := t.TempDir()
	t.Setenv("HOME", fakeHome)
	t.Setenv(agyAutoCompactOverrideEnv, "")
	figDir := t.TempDir()

	// Write agy settings.json with toolPermission=always-proceed.
	dataDir := filepath.Join(fakeHome, ".gemini", "antigravity-cli")
	if err := os.MkdirAll(dataDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dataDir, "settings.json"), []byte(`{"toolPermission":"always-proceed"}`), 0o600); err != nil {
		t.Fatal(err)
	}

	const sessionID = "snapshot-paginated"
	logDir := filepath.Join(dataDir, "brain", sessionID, ".system_generated", "logs")
	if err := os.MkdirAll(logDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(
		filepath.Join(logDir, "transcript.jsonl"),
		[]byte(`{"step_index":10,"type":"PLANNER_RESPONSE","model":"gemini-4-neon-high","input_tokens":5000,"cache_read_tokens":335000,"output_tokens":500}`+"\n"),
		0o600,
	); err != nil {
		t.Fatal(err)
	}

	// Serve the structured receipt over the Code Mode MCP HTTP endpoint for sessionID="snapshot-paginated".
	const sampleCode = `fs.readFile("README.md");`
	const sampleOut = "Wall time: 0.0100 seconds\nScript completed"
	receiptSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || r.URL.Path != "/receipts/lookup" {
			http.NotFound(w, r)
			return
		}
		if r.Header.Get("Authorization") != "Bearer receipt-tok" {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		var req receiptLookupRequest
		if err := json.UnmarshalRead(r.Body, &req); err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		if req.Code == sampleCode && req.Output == sampleOut {
			w.Header().Set("Content-Type", "application/json")
			_, _ = w.Write([]byte(`{"version":2,"items":[{"type":"commandExecution","id":"cm-read-0","command":"fs.readFile README.md","cwd":"/tmp","processId":null,"source":"agent","status":"completed","commandActions":[{"type":"read","command":"fs.readFile README.md","name":"README.md","path":"README.md"}],"aggregatedOutput":null,"exitCode":0,"durationMs":null}]}`))
			return
		}
		http.NotFound(w, r)
	}))
	defer receiptSrv.Close()

	cfg := helperAgentConfig(t, "agy", "agy")
	cfg.ContextWindow = 350_000
	b, err := New(Config{
		Agents:              []AgentConfig{cfg},
		FigureDir:           figDir,
		FigureUpstreamURL:   receiptSrv.URL + "/mcp",
		FigureUpstreamToken: "receipt-tok",
	})
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	// First call: tail page of 10 items from 50 items total.
	resp := client.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sessionID,
		"cwd":       "/tmp",
		"limit":     10,
	})
	if resp.Error != nil {
		t.Fatalf("snapshot error: %+v", resp.Error)
	}
	// Replay MUST stay server-side: client must not receive 50+ raw replay updates.
	for _, n := range client.buffered {
		if n.Method == "session/update" {
			t.Fatalf("unexpected raw replay session/update over WS during bridge/session/snapshot: %s", n.Params)
		}
	}

	var snap sessionSnapshotResult
	if err := json.Unmarshal(resp.Result, &snap); err != nil {
		t.Fatalf("unmarshal snapshot: %v", err)
	}
	if snap.TotalItems != 51 || snap.StartIndex != 41 || !snap.HasEarlier || len(snap.Items) != 10 {
		t.Fatalf("pagination got total=%d start=%d hasEarlier=%v len=%d, want 51/41/true/10",
			snap.TotalItems, snap.StartIndex, snap.HasEarlier, len(snap.Items))
	}
	last := snap.Items[len(snap.Items)-1]
	if last.Kind != "tool" || !strings.Contains(string(last.MekugiItems), `"README.md"`) {
		t.Fatalf("expected last item to have structured mekugiItems, got kind=%q items=%s", last.Kind, last.MekugiItems)
	}
	if snap.Usage == nil || snap.Usage.Used != 340500 || snap.Usage.Size != 1_000_000 {
		t.Fatalf("usage = %+v, want {Used:340500 Size:1000000}", snap.Usage)
	}
	if !strings.Contains(string(snap.Modes), "Always proceed") {
		t.Fatalf("expected reconciled Always proceed mode, got %s", snap.Modes)
	}
	if !slices.Contains(snap.RuntimeFlags, "toolPermission=always-proceed") {
		t.Fatalf("expected toolPermission=always-proceed in runtimeFlags, got %v", snap.RuntimeFlags)
	}

	// Second call: fetch earlier page via cursor without re-running session/load.
	earlierResp := client.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sessionID,
		"limit":     15,
		"before":    snap.StartIndex,
	})
	if earlierResp.Error != nil {
		t.Fatalf("earlier snapshot error: %+v", earlierResp.Error)
	}
	var earlier sessionSnapshotResult
	if err := json.Unmarshal(earlierResp.Result, &earlier); err != nil {
		t.Fatalf("unmarshal earlier snapshot: %v", err)
	}
	if earlier.StartIndex != 26 || len(earlier.Items) != 15 || !earlier.HasEarlier {
		t.Fatalf("earlier page got start=%d len=%d hasEarlier=%v, want 26/15/true",
			earlier.StartIndex, len(earlier.Items), earlier.HasEarlier)
	}

	// Simulate LRU eviction: deleting the session from cache and requesting an
	// earlier page must transparently reload instead of returning 0 items.
	b.mu.Lock()
	delete(b.sessions, sessionKey{agentID: "agy", sessionID: sessionID})
	b.mu.Unlock()
	reloadedResp := client.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": sessionID,
		"cwd":       "/tmp",
		"limit":     10,
		"before":    earlier.StartIndex,
	})
	if reloadedResp.Error != nil {
		t.Fatalf("evicted earlier snapshot error: %+v", reloadedResp.Error)
	}
	var reloaded sessionSnapshotResult
	if err := json.Unmarshal(reloadedResp.Result, &reloaded); err != nil {
		t.Fatalf("unmarshal reloaded snapshot: %v", err)
	}
	if reloaded.TotalItems != 51 || reloaded.StartIndex != 16 || len(reloaded.Items) != 10 || !reloaded.HasEarlier {
		t.Fatalf("evicted earlier page got total=%d start=%d len=%d hasEarlier=%v, want 51/16/10/true",
			reloaded.TotalItems, reloaded.StartIndex, len(reloaded.Items), reloaded.HasEarlier)
	}

	// Verify Claude external session with used > 200k clamps window to used (100%), not 1M.
	if w := (agyAdapter{}).ResolveSessionContextWindow(cfg, "claude-sonnet-4-6", 0, 210_000, false); w != 210_000 {
		t.Fatalf("claude over-window = %d, want 210000", w)
	}
}

func TestSessionRecordUserPromptAndDedupEcho(t *testing.T) {
	sess := &sessionState{}
	params := jsontext.Value(`{"sessionId":"s1","prompt":[{"type":"text","text":"hello world"}]}`)
	sess.recordUserPromptLocked(params)
	if len(sess.items) != 1 || sess.items[0].Kind != "user" || sess.items[0].Text != "hello world" {
		t.Fatalf("after recordUserPromptLocked: got %+v", sess.items)
	}
	// Live user_message_chunk echo should not duplicate while recordedPromptPending is true.
	sess.applyUpdateLocked(
		jsontext.Value(`{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello world"}}`),
		AgentConfig{}, false,
	)
	if len(sess.items) != 1 || sess.items[0].Text != "hello world" {
		t.Fatalf("live echo duplicated user message: %+v", sess.items)
	}
	// Agent response clears recordedPromptPending so later turns or replay work normally.
	sess.applyUpdateLocked(
		jsontext.Value(`{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}`),
		AgentConfig{}, false,
	)
	if len(sess.items) != 2 || sess.items[1].Kind != "assistant" || sess.items[1].Text != "hi" {
		t.Fatalf("after assistant chunk: got %+v", sess.items)
	}
	if sess.title != "hello world" {
		t.Fatalf("expected provisional title 'hello world', got %q", sess.title)
	}
}

func TestBridgeSteerCancelDoesNotClearReplacementTurn(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client := connectBridgeWS(t, b)
	newResp := client.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn.
	firstID := client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	_ = client.nextMsg() // before-disconnect update

	// Cancel and immediately start a replacement held turn (steer flow).
	cancelResp := client.call("session/cancel", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if cancelResp.Error != nil {
		t.Fatalf("session/cancel error: %+v", cancelResp.Error)
	}
	client.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	// The fixture releases the first held prompt on cancel. An explicit
	// set_mode release here would release the *replacement* if it won
	// the race. Wait for both events, in either order.
	var completed, started bool
	for !completed || !started {
		msg := client.nextMsg()
		completed = completed || string(msg.ID) == `"`+firstID+`"`
		started = started || (msg.Method == "session/update" && strings.Contains(string(msg.Params), "before-disconnect"))
	}

	attachResp := client.call("bridge/session/attach", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	var attachOut struct {
		ActiveTurn    bool  `json:"activeTurn"`
		TurnStartedAt int64 `json:"turnStartedAt"`
	}
	if err := json.Unmarshal(attachResp.Result, &attachOut); err != nil {
		t.Fatalf("unmarshal attach: %v", err)
	}
	if !attachOut.ActiveTurn || attachOut.TurnStartedAt == 0 {
		t.Fatalf("cancelled turn completion cleared replacement turn: %+v", attachOut)
	}
}

func TestCancelBroadcastsTurnEndedAndGuardsNextTurn(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "agy", "agy")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	client1 := connectBridgeWS(t, b)
	newResp := client1.call("session/new", map[string]any{"agentId": "agy"})
	var newOut struct {
		SessionID string `json:"sessionId"`
	}
	if err := json.Unmarshal(newResp.Result, &newOut); err != nil {
		t.Fatalf("unmarshal session/new: %v", err)
	}

	// Start a held turn on client1.
	client1.send("session/prompt", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})
	firstUpdate := client1.nextMsg()
	if firstUpdate.Method != "session/update" || !strings.Contains(string(firstUpdate.Params), "before-disconnect") {
		t.Fatalf("expected before-disconnect update, got %+v", firstUpdate)
	}

	// Second observer attaches via bridge/session/snapshot while activeTurn=true.
	client2 := connectBridgeWS(t, b)
	snapResp := client2.call("bridge/session/snapshot", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if snapResp.Error != nil {
		t.Fatalf("snapshot error: %+v", snapResp.Error)
	}
	var snap sessionSnapshotResult
	if err := json.Unmarshal(snapResp.Result, &snap); err != nil {
		t.Fatalf("unmarshal snapshot: %v", err)
	}
	if !snap.ActiveTurn || snap.TurnStartedAt == 0 {
		t.Fatalf("expected activeTurn=true and non-zero turnStartedAt, got %+v", snap)
	}

	// Cancel the turn; observer client2 must receive bridge/session/turn/ended with stopReason=cancelled.
	cancelResp := client1.call("session/cancel", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
	})
	if cancelResp.Error != nil {
		t.Fatalf("session/cancel error: %+v", cancelResp.Error)
	}

	var gotCancelled bool
	for range 5 {
		msg := client2.nextMsg()
		if msg.Method == "bridge/session/turn/ended" && strings.Contains(string(msg.Params), "cancelled") {
			gotCancelled = true
			break
		}
	}
	if !gotCancelled {
		t.Fatal("observer did not receive bridge/session/turn/ended on session/cancel")
	}

	// Start a new turn immediately before releasing the old cancelled prompt's response;
	// the stale cancelled prompt returning must NOT clear the new turn's active state.
	key := sessionKey{agentID: "agy", sessionID: newOut.SessionID}
	b.mu.Lock()
	sess := b.sessions[key]
	newGen := sess.turnGen
	sess.activePrompts = 1
	sess.activeTurn = true
	sess.turnCancelled = false
	b.mu.Unlock()

	// Simulate stale completion from previous generation (newGen - 1).
	b.finishPromptAndMaybeDrain(b.agents["agy"], nil, key, newGen-1, rpcMessage{Result: jsontext.Value(`{"stopReason":"cancelled"}`)}, nil)

	b.mu.Lock()
	stillActive := sess.activeTurn && sess.activePrompts == 1
	b.mu.Unlock()
	if !stillActive {
		t.Fatal("stale cancelled prompt completion cleared a newer turn's active state")
	}

	// Release the held subprocess turn so b.Close() exits cleanly.
	_ = client2.call("session/set_mode", map[string]any{
		"agentId":   "agy",
		"sessionId": newOut.SessionID,
		"modeId":    "release",
	})
}

func TestPromptWaitsForInFlightSessionLoadAndPreservesFirstMessage(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	defer func() { _ = b.Close() }()

	const sid = "gemini-draft:hold-load"
	client := connectBridgeWS(t, b)
	promptClient := connectBridgeWS(t, b)
	releaseClient := connectBridgeWS(t, b)

	// Start a snapshot load that stays in flight (simulating AlwaysReloadWhenIdle
	// racing ahead of handleSessionPrompt on a brand-new gemini-draft session).
	snapDone := make(chan rpcMessage, 1)
	go func() {
		snapDone <- client.call("bridge/session/snapshot", map[string]any{
			"agentId":   "gemini",
			"sessionId": sid,
		})
	}()

	key := sessionKey{agentID: "gemini", sessionID: sid}
	deadline := time.Now().Add(3 * time.Second)
	for {
		b.mu.Lock()
		loading := b.sessions[key] != nil && b.sessions[key].loading
		b.mu.Unlock()
		if loading {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("timed out waiting for session/load to enter loading state")
		}
		time.Sleep(10 * time.Millisecond)
	}

	// Send the first prompt while session/load is still in flight.
	promptClient.send("session/prompt", map[string]any{
		"agentId":   "gemini",
		"sessionId": sid,
		"prompt":    []map[string]any{{"type": "text", "text": "hold"}},
	})

	// Give handleSessionPrompt time to reach waitForSessionLoadLocked, then
	// verify it has not prematurely recorded the prompt or activated the turn
	// while session/load is still in flight.
	time.Sleep(50 * time.Millisecond)
	b.mu.Lock()
	sess := b.sessions[key]
	stillLoading := sess.loading
	prematureActive := sess.activeTurn
	prematureItems := len(sess.items)
	b.mu.Unlock()
	if !stillLoading || prematureActive || prematureItems != 0 {
		t.Fatalf("prompt raced with in-flight load: loading=%v activeTurn=%v items=%d", stillLoading, prematureActive, prematureItems)
	}

	// Release the held session/load (empty replay for an unpersisted draft).
	_ = releaseClient.call("session/set_mode", map[string]any{
		"agentId":   "gemini",
		"sessionId": sid,
		"modeId":    "release-load",
	})

	snapResp := <-snapDone
	if snapResp.Error != nil {
		t.Fatalf("initial snapshot error: %+v", snapResp.Error)
	}

	// Wait until the held prompt has started streaming its live update.
	var sawLiveUpdate bool
	for range 5 {
		msg := promptClient.nextMsg()
		if msg.Method == "session/update" && strings.Contains(string(msg.Params), "before-disconnect") {
			sawLiveUpdate = true
			break
		}
	}
	if !sawLiveUpdate {
		t.Fatal("expected live session/update after load completed")
	}

	// A mid-turn snapshot must contain the first user message followed by the
	// streamed assistant update (never wiped by the empty draft load).
	midSnapResp := client.call("bridge/session/snapshot", map[string]any{
		"agentId":   "gemini",
		"sessionId": sid,
	})
	if midSnapResp.Error != nil {
		t.Fatalf("mid-turn snapshot error: %+v", midSnapResp.Error)
	}
	var midSnap sessionSnapshotResult
	if err := json.Unmarshal(midSnapResp.Result, &midSnap); err != nil {
		t.Fatalf("unmarshal mid-turn snapshot: %v", err)
	}
	if !midSnap.ActiveTurn {
		t.Fatalf("expected activeTurn=true mid-turn, got %+v", midSnap)
	}
	if len(midSnap.Items) < 2 || midSnap.Items[0].Kind != "user" || midSnap.Items[0].Text != "hold" {
		t.Fatalf("first user message missing from mid-turn snapshot: %+v", midSnap.Items)
	}

	// Release the held prompt so the test exits cleanly.
	_ = releaseClient.call("session/set_mode", map[string]any{
		"agentId":   "gemini",
		"sessionId": sid,
		"modeId":    "release",
	})
}
