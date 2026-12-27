package webui

import (
	"context"
	json "encoding/json/v2"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// Run after just webui. These fixtures exercise the built application with
// scripted native JSON-RPC, without an installed runtime or model connection.
func runBrowserFixture(t *testing.T, name string) []byte {
	t.Helper()
	return runBrowserAt(t, name, nil)
}

func runBrowserAt(t *testing.T, name string, setup func(*testing.T, string, string)) []byte {
	t.Helper()
	if os.Getenv("MEKUGI_TEST_WEBUI_BROWSER") != "1" {
		t.Skip("set MEKUGI_TEST_WEBUI_BROWSER=1 after just webui")
	}
	var opts Options
	if setup != nil {
		opts.MachinesFile = filepath.Join(t.TempDir(), "machines.json")
	}
	playwright, err := filepath.Abs("app/node_modules/.bin/playwright")
	if err != nil {
		t.Fatal(err)
	}
	server := httptest.NewServer(NewHandler(opts))
	t.Cleanup(server.Close)
	if setup != nil {
		setup(t, server.URL, opts.MachinesFile)
	}
	workspace := t.TempDir()
	session := "-s=mekugi-" + name + "-" + server.Listener.Addr().String()
	// Session names double as filesystem names in playwright-cli.
	session = strings.ReplaceAll(session, ":", "-")
	ctx, cancel := context.WithTimeout(t.Context(), time.Minute)
	defer cancel()
	run := func(ctx context.Context, args ...string) []byte {
		t.Helper()
		command := exec.CommandContext(ctx, playwright, append([]string{"cli", session}, args...)...)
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
		command := exec.CommandContext(ctx, playwright, "cli", session, "close")
		command.Dir = workspace
		_ = command.Run()
	})
	fixture, err := filepath.Abs(filepath.Join("testdata/browser", name+".js"))
	if err != nil {
		t.Fatal(err)
	}
	run(ctx, "open", "--browser=chromium", server.URL)
	return run(ctx, "run-code", "--filename="+fixture)
}

func compareBrowserBaseline(t *testing.T, name string) {
	t.Helper()
	output := runBrowserFixture(t, name)
	_, result, ok := strings.Cut(string(output), "### Result\n")
	if !ok {
		t.Fatalf("missing rendered browser baseline:\n%s", output)
	}
	result, _, _ = strings.Cut(result, "\n### ")
	var rendered string
	if err := json.Unmarshal([]byte(strings.TrimSpace(result)), &rendered); err != nil {
		t.Fatalf("decode rendered browser baseline: %v\n%s", err, output)
	}
	baseline := filepath.Join("testdata/browser", name+".txt")
	if os.Getenv("MEKUGI_UPDATE_UI_SNAPSHOTS") == "1" {
		if err := os.WriteFile(baseline, []byte(rendered), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(baseline)
	if err != nil {
		t.Fatal(err)
	}
	if string(want) != rendered {
		t.Fatalf("rendered browser output differs from %s:\n%s", baseline, rendered)
	}
}

func TestBrowserSessionRenderMatrix(t *testing.T) {
	compareBrowserBaseline(t, "session-render")
}

func TestBrowserHookTrust(t *testing.T) {
	compareBrowserBaseline(t, "hook-trust")
}

func TestBrowserLiveDiff(t *testing.T) {
	compareBrowserBaseline(t, "live-diff")
}

func TestBrowserAgentRoster(t *testing.T) {
	runBrowserFixture(t, "agent-roster")
}

func TestBrowserThreadCards(t *testing.T) {
	runBrowserFixture(t, "thread-cards")
}

func TestBrowserFleet(t *testing.T) {
	compareBrowserBaseline(t, "fleet")
}

func TestBrowserEditReceipts(t *testing.T) {
	compareBrowserBaseline(t, "edit-receipts")
}

func TestBrowserPermissionReconnect(t *testing.T) {
	runBrowserFixture(t, "permission-reconnect")
}

func TestBrowserDictation(t *testing.T) {
	runBrowserFixture(t, "dictation")
}
