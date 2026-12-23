package launch

import (
	"os/exec"
	"testing"
)

func TestBuildACPBridgeDefaultAgy(t *testing.T) {
	origLookPath := lookPath
	t.Cleanup(func() { lookPath = origLookPath })

	t.Run("default skips agy when absent from PATH", func(t *testing.T) {
		lookPath = func(string) (string, error) {
			return "", exec.ErrNotFound
		}
		bridge, err := buildACPBridge("", true, false, "http://127.0.0.1:1/mcp", "", "")
		if err != nil {
			t.Fatalf("buildACPBridge returned error: %v", err)
		}
		if bridge != nil {
			_ = bridge.Close()
			t.Fatal("expected nil bridge when agy is not on PATH")
		}
	})

	t.Run("explicit disable skips agy even when on PATH", func(t *testing.T) {
		lookPath = func(string) (string, error) {
			return "/usr/bin/agy", nil
		}
		bridge, err := buildACPBridge("", false, true, "http://127.0.0.1:1/mcp", "", "")
		if err != nil {
			t.Fatalf("buildACPBridge returned error: %v", err)
		}
		if bridge != nil {
			_ = bridge.Close()
			t.Fatal("expected nil bridge when --acp-agy=false")
		}
	})

	t.Run("default enables agy when on PATH", func(t *testing.T) {
		t.Setenv("PATH", t.TempDir())
		lookPath = func(string) (string, error) {
			return "/nonexistent-test-agy", nil
		}
		bridge, err := buildACPBridge("", true, false, "http://127.0.0.1:1/mcp", "", t.TempDir())
		if err != nil {
			t.Fatalf("buildACPBridge returned error: %v", err)
		}
		if bridge == nil {
			t.Fatal("expected non-nil bridge when agy is on PATH")
		}
		defer func() { _ = bridge.Close() }()
		agents := bridge.ListAgents()
		if len(agents) != 1 || agents[0].ID != "agy" {
			t.Fatalf("unexpected agents: %+v", agents)
		}
	})
}
