package launch

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestNativeHistoryPTY(t *testing.T) {
	if _, err := exec.LookPath("mekugi-app-server"); err != nil && os.Getenv("MEKUGI_REQUIRE_NATIVE_INTEGRATION") == "" {
		t.Skip("mekugi-app-server not on PATH")
	}
	t.Setenv("HOME", shortTempDir(t))
	ctx, workspace := startWalkthroughServer(t, os.Stderr)
	const reply = "This is a scripted preview."
	const prompt = "history-accepted"
	const stash = prompt + "-stash"
	const draft = stash + "-draft"
	for _, step := range []struct{ name, recall string }{
		{"submit", ""}, {"disabled", ""}, {"stash", prompt}, {"quit", stash}, {"verify", draft},
	} {
		if !t.Run(step.name, func(t *testing.T) {
			ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
			defer cancel()
			cmd := exec.CommandContext(ctx, os.Args[0], "--ansi-faint=off", "codex")
			if step.name == "disabled" {
				cmd.Args = append(cmd.Args, "-c", `history.persistence="none"`)
			}
			cmd.Dir = workspace
			cmd.Env = append(os.Environ(), "MEKUGI_RELOAD_PTY_TEST=1", "TERM=xterm-256color")
			output, chunks, send, await := startNativePTY(t, ctx, cancel, cmd)
			shown := await("gpt-6-luna")
			if step.recall != "" {
				if strings.Contains(shown, step.recall) {
					t.Fatal("prefilled")
				}
				send("\x1b[A")
				t.Logf("Up in PID %d\n%s", cmd.Process.Pid, await("❯ "+step.recall))
			}
			// Final text may arrive before turn/completed. Wait until the
			// terminal reports idle before quitting or opening another turn.
			awaitReply := func() {
				t.Helper()
				await(reply)
				if strings.LastIndex(output.String(), "7501;state=working") > strings.LastIndex(output.String(), "7501;state=idle") {
					output.Reset()
					await("7501;state=idle")
				}
			}
			switch step.name {
			case "submit":
				send(prompt + "\r")
				awaitReply()
				send("/quit\r")
			case "disabled":
				send("private-prompt\r")
				awaitReply()
				send("private-draft")
				await("private-draft")
				send("\x03\x03")
			case "stash":
				send("-stash")
				await(stash)
				send("\x03\x03")
			case "quit":
				send("-edited")
				await(stash + "-edited")
				send("\r")
				awaitReply()
				send("/oneoff check\r")
				await("One-off")
				awaitReply()
				send("\x021")
				await(stash + "-edited")
				send(draft)
				clickNativeTab(t, send, await(draft), "One-off")
				awaitReply()
				send("/quit\r")
			case "verify":
				send("-edited")
				await(draft + "-edited")
				send("\x03\x03")
			}
			for chunk := range chunks {
				output.Write(chunk)
			}
			if err := cmd.Wait(); err != nil {
				t.Fatalf("quit: %v\n%s", err, output)
			}
			if step.name == "disabled" {
				history, err := os.ReadFile(filepath.Join(os.Getenv("CODEX_HOME"), "history.jsonl"))
				if err != nil || strings.Contains(string(history), "private-") {
					t.Fatalf("history with persistence disabled: %s (%v)", history, err)
				}
			}
		}) {
			return
		}
	}
}
