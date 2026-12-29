//go:build codex_e2e && e2e

package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"
)

// Give the provider a broken fixture, but not the repair syntax or target.
// Verify the actual calls and their outputs in the next request, not the answer.
func TestExecRecoveryLiveOpenAI(t *testing.T) {
	model := strings.TrimSpace(os.Getenv("MEKUGI_E2E_MODEL"))
	if model == "" {
		t.Fatal("MEKUGI_E2E_MODEL must be set")
	}
	t.Setenv("XDG_STATE_HOME", t.TempDir())
	traceRoot, workspace := t.TempDir(), t.TempDir()
	environment := liveOpenAIEnvironment(t, traceRoot)
	var fixture strings.Builder
	fixture.WriteString("const factor = ;\nconst rows = [\n")
	for i := 1; i <= 24; i++ {
		fmt.Fprintf(&fixture, "  \"row-%02d: the quick brown fox jumps over the lazy dog in the forest\",\n", i)
	}
	fixture.WriteString("];\ntext('RECOVERED-' + (rows.length * factor));")
	terminal := startAppResumeTerminalWithIntegration(t, func(ctx context.Context) *exec.Cmd {
		cmd := exec.CommandContext(ctx, "mekugi-app-server", "-c", fmt.Sprintf("model=%q", model),
			"-c", `model_provider="openai"`, "-c", "features.plugins=false", "-c", `model_reasoning_effort="low"`,
			"-c", fmt.Sprintf("developer_instructions=%q", "Broken test fixture:\n"+fixture.String()))
		cmd.Env, cmd.Dir = environment, workspace
		return cmd
	}, "", appServerIntegration{timeout: 4 * time.Minute})
	terminal.awaitReady()
	terminal.send("Run the entire broken test fixture verbatim in exec, including all 24 rows and the intentional syntax error. " +
		"After it fails, follow the diagnostic to set factor to 7 without resending the script. " +
		"Use only these two exec calls. Answer with the observed output.\r")
	terminal.awaitStatus("Completed")
	terminal.quit()

	samples := readLiveInferences(t, traceRoot)
	for _, s := range samples {
		actual := e2eStringField(s.Fields, "model")
		t.Logf("provider=%s model=%s input=%d cached=%d", s.Provider, actual, s.InputTokens, s.CachedTokens)
		if s.Provider != "OpenAI" || actual != model {
			t.Fatalf("expected live OpenAI model %s", model)
		}
	}
	type call struct {
		id, input string
	}
	var calls []call
	outputs := make(map[string]string)
	for _, raw := range samples[len(samples)-1].Input {
		var item map[string]jsontext.Value
		if err := json.Unmarshal(raw, &item); err != nil {
			t.Fatal(err)
		}
		id := e2eStringField(item, "call_id")
		switch e2eStringField(item, "type") {
		case "custom_tool_call":
			if e2eStringField(item, "name") == "exec" {
				calls = append(calls, call{id, e2eStringField(item, "input")})
			}
		case "custom_tool_call_output":
			var parts []struct {
				Text string `json:"text"`
			}
			if item["output"].Kind() == '"' {
				outputs[id] = e2eStringField(item, "output")
			} else if err := json.Unmarshal(item["output"], &parts); err != nil {
				t.Fatal(err)
			}
			for _, p := range parts {
				outputs[id] += p.Text
			}
		}
	}
	if len(calls) != 2 {
		t.Fatalf("got %d exec calls, want failure then repair", len(calls))
	}
	first, repair := calls[0], calls[1]
	failed, fixed := outputs[first.id], outputs[repair.id]
	t.Logf("exec (%d bytes): %s\nrepair (%d bytes): %s\n%s", len(first.input), failed, len(repair.input), repair.input, fixed)
	if len(first.input) < 1500 || !strings.Contains(failed, "Script failed") || !strings.Contains(failed, "SyntaxError") ||
		strings.Count(failed, "Recover: ") != 1 {
		t.Fatal("missing large failure with one repair hint")
	}
	header, diff, ok := strings.Cut(repair.input, "\n")
	var pragma struct {
		Recover string `json:"recover"`
	}
	if !ok || len(repair.input) >= len(first.input) || !strings.Contains(diff, "@@") ||
		json.Unmarshal([]byte(strings.TrimPrefix(header, "// @exec:")), &pragma) != nil ||
		pragma.Recover == "" || !strings.Contains(failed, pragma.Recover) ||
		!strings.Contains(fixed, "Script completed") || !strings.Contains(fixed, "RECOVERED-168") {
		t.Fatal("expected a compact edit of the offered target and the repaired script's output")
	}
}
