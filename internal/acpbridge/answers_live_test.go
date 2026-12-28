//go:build e2e

package acpbridge

import (
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// This spends one prompt on the selected provider. Do not send the user's
// instruction files or let cookie rotation update their connector state.
func TestLiveProviderAnswer(t *testing.T) {
	id := os.Getenv("MEKUGI_ANSWER_LIVE")
	if id == "" {
		t.Skip("set MEKUGI_ANSWER_LIVE to agy or gemini")
	}
	bin := os.Getenv("MEKUGI_ANSWER_TEST_BIN")
	if bin == "" {
		t.Fatal("set MEKUGI_ANSWER_TEST_BIN to the staged mekugi-app-server")
	}
	dir := t.TempDir()
	state := defaultMekugiStateBase()
	t.Setenv("XDG_STATE_HOME", dir)
	var agent AgentConfig
	switch id {
	case "agy":
		agent = AgyDefaultConfig(dir, "", "")
	case "gemini":
		src := os.Getenv("GEMINI_COOKIE_FILE")
		if src == "" {
			src = filepath.Join(state, "mekugi", "gemini", "cookies.json")
		}
		data, err := os.ReadFile(src)
		if err != nil {
			t.Fatal(err)
		}
		cookies := filepath.Join(t.TempDir(), "cookies.json")
		if err := os.WriteFile(cookies, data, 0o600); err != nil {
			t.Fatal(err)
		}
		adapter, err := filepath.Abs("gemini/acp-adapter.ts")
		if err != nil {
			t.Fatal(err)
		}
		agent = AgentConfig{ID: id, Kind: id, Label: "Gemini", Command: "bun", Args: []string{adapter},
			Env: map[string]string{"GEMINI_COOKIE_FILE": cookies, "HOME": dir}, DefaultCwd: dir, AutoAuthMethod: "gemini-cookies"}
	default:
		t.Fatal("unknown provider")
	}
	b, err := New(Config{EnvironmentFactsBin: bin, Agents: []AgentConfig{agent}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = b.Close() })
	ws := connectBridgeWS(t, b)
	updates, previews := 0, 0
	request := func(client *testWSClient, method string, params any) rpcMessage {
		t.Helper()
		want := `"` + client.send(method, params) + `"`
		deadline := time.After(2 * time.Minute)
		for {
			select {
			case msg := <-client.msgs:
				if string(msg.ID) == want {
					if msg.Error != nil {
						t.Fatalf("%s: %s", method, msg.Error.Message)
					}
					return msg
				}
				if msg.Method == "session/update" && strings.Contains(string(msg.Params), "agent_message_chunk") {
					updates++
					if strings.Contains(string(msg.Params), `"ui":{`) {
						previews++
					}
				}
			case <-client.done:
				t.Fatal("connection closed")
			case <-deadline:
				t.Fatalf("%s timed out", method)
			}
		}
	}
	created := request(ws, "session/new", map[string]any{"agentId": id, "geminiContext": false})
	var session struct {
		ID string `json:"sessionId"`
	}
	if err := json.Unmarshal(created.Result, &session); err != nil || session.ID == "" {
		t.Fatal("missing session")
	}
	const prompt = "No tools. Reply with the following markdown verbatim, including the fence (no outer fence):\n\nMonthly cost\n\n```mekugi-ui\nconst [n, setN] = useState(4);\n<Slider label=\"Users\" min={1} max={10} step={1} value={n} onChange={setN}/>\n<Text>Monthly: {n * 5}</Text>\n<Math tex=\"C(n)=5n\" display={true}/>\n```\n\nEnd."
	result := request(ws, "session/prompt", map[string]any{"agentId": id, "sessionId": session.ID, "prompt": []map[string]string{{"type": "text", "text": prompt}}})
	t.Logf("%s: %d streamed updates, %d preview patches", id, updates, previews)
	if updates == 0 || !strings.Contains(string(result.Result), "end_turn") {
		t.Fatal("turn did not stream and settle")
	}
	for _, refresh := range []bool{false, true} {
		snapshot := request(connectBridgeWS(t, b), "bridge/session/snapshot", map[string]any{"agentId": id, "sessionId": session.ID, "refresh": refresh})
		var snap sessionSnapshotResult
		if err := json.Unmarshal(snapshot.Result, &snap); err != nil {
			t.Fatal(err)
		}
		var answer string
		for _, it := range snap.Items {
			if it.Kind == "assistant" {
				if it.Streaming || it.UI != nil {
					t.Fatal("draft survived settlement")
				}
				answer += it.Text
			}
		}
		for _, part := range []string{"mekugi-view", "Slider", "Monthly", "Math", "End"} {
			if !strings.Contains(answer, part) {
				t.Fatalf("refresh=%v: missing %q in %d assistant bytes", refresh, part, len(answer))
			}
		}
		t.Logf("refresh=%v: %d projected bytes including slider, formula and trailing prose", refresh, len(answer))
	}
}
