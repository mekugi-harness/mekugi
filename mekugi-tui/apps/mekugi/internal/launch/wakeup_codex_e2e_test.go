//go:build codex_e2e

package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os/exec"
	"testing"
	"time"
)

func testSteerWaitingReminder(t *testing.T) {
	provider := &toolFrontendCodexProvider{
		program:   `text(await tools.wait_for({after:"1d",reason:"I'll compare SSD writes."}))`,
		expected:  []string{"steered"},
		finalText: "The check is still scheduled.",
	}
	newCommand := resumeFixtureCommand(t, provider)
	terminal := startAppResumeTerminal(t, func(ctx context.Context) *exec.Cmd {
		cmd := newCommand(ctx)
		cmd.Args = append(cmd.Args, "--managed-daemon")
		return cmd
	}, "")
	terminal.awaitReady()
	thread := readScheduledWakeup(terminal, "Compare SSD writes tomorrow")
	if len(thread.Turns) != 1 || thread.Turns[0].Status != "inProgress" {
		t.Fatal("registration did not keep the original turn active")
	}
	terminal.send("What are you waiting for?\r")
	terminal.await(provider.finalText)
	terminal.awaitThreadIdle(thread.ID)
	terminal.quit()
}

// A live wait keeps the turn open. Observe registration, not turn completion.
func readScheduledWakeup(terminal *appResumeTerminal, prompt string) directWireThread {
	t := terminal.t
	t.Helper()
	wire, err := dialNativeAppServer(terminal.ctx, terminal.socket)
	if err != nil {
		t.Fatal(err)
	}
	defer wire.Close()
	terminal.send(prompt + "\r")
	var threadID string
	for threadID == "" {
		select {
		case event, ok := <-wire.Events():
			if !ok {
				t.Fatal("connection closed before wake-up registration")
			}
			if event.Method != "thread/wakeups/changed" {
				continue
			}
			var snapshot struct {
				NextAt map[string]int64 `json:"nextAt"`
			}
			if err := json.Unmarshal(event.Params, &snapshot); err != nil {
				t.Fatal(err)
			}
			if len(snapshot.NextAt) > 1 {
				t.Fatal("expected one isolated thread")
			}
			for id := range snapshot.NextAt {
				threadID = id
			}
		case frame, ok := <-terminal.frames:
			if !ok {
				t.Fatal("terminal closed before wake-up registration")
			}
			terminal.screen.Write(frame)
		case <-terminal.ctx.Done():
			t.Fatalf("no wake-up registered\n%s", terminal.screen.String())
		}
	}

	// Database notification can precede receipt publication.
	params := map[string]any{"threadId": threadID, "includeTurns": true}
	ticker := time.NewTicker(50 * time.Millisecond)
	defer ticker.Stop()
	for {
		var read struct {
			Thread directWireThread `json:"thread"`
		}
		if err := wire.Call(terminal.ctx, "thread/read", params, &read); err != nil {
			t.Fatal(err)
		}
		for _, turn := range read.Thread.Turns {
			for _, raw := range turn.Items {
				var item map[string]jsontext.Value
				if err := json.Unmarshal(raw, &item); err != nil {
					t.Fatal(err)
				}
				if e2eStringField(item, "type") == "functionCallOutput" && e2eStringField(item, "name") == "schedule_wakeup" {
					return read.Thread
				}
			}
		}
		select {
		case <-ticker.C:
		case <-terminal.ctx.Done():
			t.Fatal("no schedule receipt")
		}
	}
}
