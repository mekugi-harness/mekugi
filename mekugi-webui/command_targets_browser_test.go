package webui

import (
	"context"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// Run after just webui. Verifies interactive CommandStepDetail target pills,
// ranged file preview, cwd-relative resolution, non-file operands, and Saved
// Diff jumps beyond the first page in a real browser.
func TestBrowserCommandTargetNavigation(t *testing.T) {
	if os.Getenv("MEKUGI_TEST_WEBUI_BROWSER") != "1" {
		t.Skip("set MEKUGI_TEST_WEBUI_BROWSER=1 after just webui")
	}
	playwright, err := exec.LookPath("playwright-cli")
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(Handler())
	t.Cleanup(server.Close)
	workspace := t.TempDir()
	session := "-s=mekugi-cmd-targets-" + strings.TrimPrefix(server.Listener.Addr().String(), "127.0.0.1:")
	ctx, cancel := context.WithTimeout(t.Context(), time.Minute)
	defer cancel()
	run := func(ctx context.Context, args ...string) []byte {
		t.Helper()
		command := exec.CommandContext(ctx, playwright, append([]string{session}, args...)...)
		command.Dir = workspace
		output, err := command.CombinedOutput()
		if err != nil || strings.Contains(string(output), "### Error") {
			t.Fatalf("playwright %s: %v\n%s", args[0], err, output)
		}
		return output
	}
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		command := exec.CommandContext(ctx, playwright, session, "close")
		command.Dir = workspace
		_ = command.Run()
	})
	fixture, err := filepath.Abs("testdata/browser/command-targets.js")
	if err != nil {
		t.Fatal(err)
	}
	run(ctx, "open", server.URL)
	run(ctx, "run-code", "--filename="+fixture)
}
