package launch_test

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch"
	"github.com/mekugi-harness/mekugi/internal/acpbridge"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

type diagnosticLines chan string

func (lines diagnosticLines) Write(data []byte) (int, error) {
	lines <- string(data)
	return len(data), nil
}

func TestConnectorCLI(t *testing.T) {
	// Signal delivery is process-wide; keep this test outside parallel execution.
	for _, tc := range []struct {
		args []string
		code int
	}{{[]string{"--help"}, 0}, {[]string{"--unknown"}, 2}, {[]string{"extra"}, 2}} {
		if code := launch.RunConnector(t.Context(), tc.args, &bytes.Buffer{}); code != tc.code {
			t.Fatalf("arguments %v: exit %d", tc.args, code)
		}
	}
	directory, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	socket := filepath.Join(directory, "s")
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	diagnostics, done := make(diagnosticLines, 8), make(chan int, 1)
	go func() {
		done <- launch.RunConnector(ctx, []string{"--listen", "127.0.0.1:0", "--socket", socket, "--acp-agy=false", "--origin", "https://one.example", "--origin", "https://two.example"}, diagnostics)
	}()
	next := func() string {
		t.Helper()
		select {
		case line := <-diagnostics:
			return line
		case code := <-done:
			t.Fatalf("connector exited early: %d", code)
		case <-time.After(5 * time.Second):
			t.Fatal("connector diagnostic timed out")
		}
		return ""
	}
	ready := next()
	address, _, _ := strings.Cut(strings.TrimPrefix(ready, "Connector listening on "), ". Token file:")
	path := filepath.Join(directory, "connector", "token")
	read := func() string {
		t.Helper()
		data, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		return strings.TrimSpace(string(data))
	}
	old := read()
	status := func(token, origin string) int {
		t.Helper()
		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		defer cancel()
		conn, _, err := websocket.Dial(ctx, "ws://"+address+controlapi.RPCPath, &websocket.DialOptions{
			HTTPHeader: http.Header{"Origin": []string{origin}}, Subprotocols: []string{controlapi.RPCSubprotocol},
		})
		if err != nil {
			t.Fatal(err)
		}
		defer conn.CloseNow()
		params, _ := json.Marshal(&struct {
			Version string `json:"version"`
			Token   string `json:"token,omitempty"`
		}{Version: controlapi.ProtocolVersion, Token: token})
		message, _ := json.Marshal(&controlapi.RPCMessage{JSONRPC: "2.0", ID: []byte("1"), Method: "initialize", Params: params})
		if err := conn.Write(ctx, websocket.MessageText, message); err != nil {
			t.Fatal(err)
		}
		_, data, err := conn.Read(ctx)
		if err != nil {
			t.Fatal(err)
		}
		var response controlapi.RPCMessage
		if err := json.Unmarshal(data, &response); err != nil || response.Error == nil || response.Error.Data == nil {
			t.Fatalf("invalid initialization refusal: %s, %v", data, err)
		}
		return response.Error.Data.Status
	}
	if got := status(old, "https://one.example"); got != 502 {
		t.Fatalf("unavailable server status = %d", got)
	}
	if err := syscall.Kill(os.Getpid(), syscall.SIGHUP); err != nil {
		t.Fatal(err)
	}
	rotated := next()
	fresh := read()
	if old == fresh || !strings.Contains(rotated, "token rotated") || strings.Contains(ready+rotated, old) || strings.Contains(ready+rotated, fresh) {
		t.Fatal("rotation did not privately publish a replacement")
	}
	if got := status(old, "https://one.example"); got != 401 {
		t.Fatalf("old token status = %d", got)
	}
	if got := status(fresh, "https://two.example"); got != 502 {
		t.Fatalf("replacement token or second origin status = %d", got)
	}
	cancel()
	select {
	case code := <-done:
		if code != 0 {
			t.Fatalf("canceled connector exit = %d", code)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("connector did not stop")
	}
}

const connectorCLIACPHelperEnv = "MEKUGI_CONNECTOR_CLI_ACP_HELPER"

func TestConnectorCLIACPHelperProcess(t *testing.T) {
	if os.Getenv(connectorCLIACPHelperEnv) != "1" {
		return
	}
	reader := bufio.NewReaderSize(os.Stdin, 1<<20)
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) > 0 {
			var msg controlapi.RPCMessage
			if json.Unmarshal(line, &msg) == nil && msg.Method != "" {
				var result jsontext.Value
				switch msg.Method {
				case "initialize":
					result = jsontext.Value(`{"protocolVersion":1,"agentInfo":{"name":"connector-fake-acp","version":"1.0"},"agentCapabilities":{"loadSession":true},"authMethods":[]}`)
				default:
					result = jsontext.Value(`{}`)
				}
				reply, _ := json.Marshal(&controlapi.RPCMessage{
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

func TestConnectorCLIWithACPConfigFlag(t *testing.T) {
	t.Setenv(connectorCLIACPHelperEnv, "1")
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
			Args:    []string{"-test.run=^TestConnectorCLIACPHelperProcess$"},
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

	req, _ := http.NewRequestWithContext(t.Context(), http.MethodGet, "http://"+address+controlapi.ACPFiguresPath+"fig_cli_1", nil)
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
