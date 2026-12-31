package launch

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestReadTurnBridgeToken(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()

	t.Run("plain token file", func(t *testing.T) {
		p := filepath.Join(dir, "plain")
		if err := os.WriteFile(p, []byte("  abcdef0123456789abcdef0123456789  \n"), 0o600); err != nil {
			t.Fatal(err)
		}
		got, err := readTurnBridgeToken(p)
		if err != nil || got != "abcdef0123456789abcdef0123456789" {
			t.Fatalf("readTurnBridgeToken = (%q, %v)", got, err)
		}
	})

	t.Run("env file with comments and quotes", func(t *testing.T) {
		p := filepath.Join(dir, "env")
		content := "# secret\n\nexport MEKUGI_TURN_BRIDGE_TOKEN=\"tok_123456789012345678901234567890\"\n"
		if err := os.WriteFile(p, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		got, err := readTurnBridgeToken(p)
		if err != nil || got != "tok_123456789012345678901234567890" {
			t.Fatalf("readTurnBridgeToken = (%q, %v)", got, err)
		}
	})

	t.Run("empty file errors", func(t *testing.T) {
		p := filepath.Join(dir, "empty")
		if err := os.WriteFile(p, []byte("# only comment\n"), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := readTurnBridgeToken(p); err == nil {
			t.Fatal("expected error for empty token file")
		}
	})
}

func TestStartTurnBridgeSupervision(t *testing.T) {
	binDir := t.TempDir()
	stateHome := t.TempDir()
	outFile := filepath.Join(t.TempDir(), "captured.txt")
	tokenFile := filepath.Join(t.TempDir(), "turn-bridge.env")
	if err := os.WriteFile(tokenFile, []byte("MEKUGI_TURN_BRIDGE_TOKEN=secret_token_012345678901234567890123\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	fakeServer := filepath.Join(binDir, "mekugi-app-server")
	script := "#!/bin/sh\n" +
		"printf 'ARGS=%s\\nTOKEN=%s\\nCODEX_HOME=%s\\n' \"$*\" \"$MEKUGI_TURN_BRIDGE_TOKEN\" \"$CODEX_HOME\" > " + outFile + "\n" +
		"printf 'Turn bridge listening on 127.0.0.1:45678\\n' >&2\n" +
		"trap 'exit 0' TERM INT\n" +
		"while :; do sleep 1; done\n"
	if err := os.WriteFile(fakeServer, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}

	t.Setenv("PATH", binDir+":"+os.Getenv("PATH"))
	t.Setenv("XDG_STATE_HOME", stateHome)
	t.Setenv("CODEX_HOME", "/should/not/be/inherited")
	t.Setenv("MEKUGI_TURN_BRIDGE_TOKEN", "wrong_inherited_token")

	var stderr bytes.Buffer
	proc, err := startTurnBridge("127.0.0.1:45678", tokenFile, &stderr)
	if err != nil {
		t.Fatalf("startTurnBridge: %v", err)
	}
	if proc.addr != "127.0.0.1:45678" {
		t.Fatalf("addr = %q, want 127.0.0.1:45678", proc.addr)
	}

	captured, err := os.ReadFile(outFile)
	if err != nil {
		t.Fatalf("read captured env: %v", err)
	}
	got := string(captured)
	if !strings.Contains(got, "ARGS=--turn-bridge-listen 127.0.0.1:45678\n") {
		t.Fatalf("unexpected args: %q", got)
	}
	if !strings.Contains(got, "TOKEN=secret_token_012345678901234567890123\n") {
		t.Fatalf("unexpected token: %q", got)
	}
	wantHome := filepath.Join(stateHome, "mekugi-turn-bridge")
	if !strings.Contains(got, "CODEX_HOME="+wantHome+"\n") {
		t.Fatalf("unexpected CODEX_HOME: %q (want %s)", got, wantHome)
	}

	if err := proc.close(); err != nil {
		t.Fatalf("close turn bridge: %v", err)
	}
	select {
	case <-proc.done:
	case <-time.After(2 * time.Second):
		t.Fatal("turn bridge done channel did not close")
	}
}

func TestRunConnectorTurnBridgeFlagValidation(t *testing.T) {
	for _, args := range [][]string{
		{"--turn-bridge-listen", "127.0.0.1:8765"},
		{"--turn-bridge-token-file", "/tmp/tok"},
	} {
		var stderr bytes.Buffer
		if code := RunConnector(t.Context(), args, &stderr); code != 2 {
			t.Fatalf("args %v: exit = %d, want 2 (stderr=%q)", args, code, stderr.String())
		}
	}
}
