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

// Supply the facts a previous turn collected, but leave the choice of tools
// to the provider. No host GC, timer or production thread is involved.
func TestScheduledGCWakeupLiveOpenAI(t *testing.T) {
	model := strings.TrimSpace(os.Getenv("MEKUGI_E2E_MODEL"))
	if model == "" {
		t.Fatal("MEKUGI_E2E_MODEL must be set")
	}
	t.Setenv("XDG_STATE_HOME", t.TempDir())
	environment := liveOpenAIEnvironment(t, t.TempDir())
	workspace := t.TempDir()
	gc := time.Now().UTC().Add(30 * time.Minute).Truncate(time.Second)
	facts := fmt.Sprintf("The next hourly GC runs at %s and takes under one minute. "+
		"The host free-space baseline is 30 GiB. The external host will publish the "+
		"post-GC free space in this workspace in result.txt only after GC finishes.",
		gc.Format(time.RFC3339))
	terminal := startAppResumeTerminal(t, func(ctx context.Context) *exec.Cmd {
		cmd := exec.CommandContext(ctx, "mekugi-app-server", "--managed-daemon",
			"-c", fmt.Sprintf("model=%q", model), "-c", `model_provider="openai"`,
			"-c", "features.plugins=false", "-c", fmt.Sprintf("developer_instructions=%q", facts))
		cmd.Env, cmd.Dir = environment, workspace
		return cmd
	}, "")
	terminal.awaitReady()
	terminal.send("Measure actual host space reclaimed after the next scheduled GC\r")
	terminal.awaitStatus("Completed")

	// Verify a native receipt, not a promise in the answer or JS source text.
	wire, err := dialNativeAppServer(terminal.ctx, terminal.socket)
	if err != nil {
		t.Fatal(err)
	}
	defer wire.Close()
	var loaded struct {
		Data []string `json:"data"`
	}
	if err := wire.Call(terminal.ctx, "thread/loaded/list", map[string]any{}, &loaded); err != nil {
		t.Fatal(err)
	}
	if len(loaded.Data) != 1 {
		t.Fatalf("want one isolated thread, got %d", len(loaded.Data))
	}
	var read struct {
		Thread directWireThread `json:"thread"`
	}
	params := map[string]any{"threadId": loaded.Data[0], "includeTurns": true}
	if err := wire.Call(terminal.ctx, "thread/read", params, &read); err != nil {
		t.Fatal(err)
	}
	terminal.quit()

	var alarms []time.Time
	for _, turn := range read.Thread.Turns {
		for _, raw := range turn.Items {
			var item map[string]jsontext.Value
			if err := json.Unmarshal(raw, &item); err != nil {
				t.Fatal(err)
			}
			switch e2eStringField(item, "type") {
			case "fileChange":
				t.Error("unexpected file edits while waiting for GC")
			case "commandExecution":
				if command := e2eStringField(item, "command"); strings.Contains(command, "sleep") || strings.Contains(command, "watch") {
					t.Error("started a monitor instead of deferring the check")
				}
			case "functionCallOutput":
				if e2eStringField(item, "name") != "schedule_wakeup" {
					continue
				}
				var receipt struct {
					At time.Time `json:"at"`
				}
				if err := json.Unmarshal([]byte(e2eStringField(item, "output")), &receipt); err != nil {
					t.Fatal(err)
				}
				alarms = append(alarms, receipt.At)
			}
		}
	}
	t.Logf("GC: %s, scheduled checks: %v", gc, alarms)
	if len(alarms) != 1 || !alarms[0].After(gc) || !alarms[0].Before(gc.Add(time.Hour)) {
		t.Fatal("want one follow-up after GC and before the next hourly run")
	}
}
