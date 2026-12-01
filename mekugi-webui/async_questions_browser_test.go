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

// Run after just webui. The browser uses the built application and a scripted
// native JSON-RPC peer, without an installed app server or model connection.
func TestBrowserAsyncQuestions(t *testing.T) {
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
	session := "-s=mekugi-questions-" + strings.TrimPrefix(server.Listener.Addr().String(), "127.0.0.1:")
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
	fixture, err := filepath.Abs("testdata/browser/async-questions.js")
	if err != nil {
		t.Fatal(err)
	}
	run(ctx, "open", server.URL)
	output := run(ctx, "run-code", "--filename="+fixture)
	_, result, ok := strings.Cut(string(output), "### Result\n")
	if !ok {
		t.Fatalf("missing rendered question baseline:\n%s", output)
	}
	result, _, _ = strings.Cut(result, "\n### ")
	var rendered string
	if err := json.Unmarshal([]byte(strings.TrimSpace(result)), &rendered); err != nil {
		t.Fatalf("decode rendered question baseline: %v\n%s", err, output)
	}
	const baseline = "testdata/browser/async-questions.txt"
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
		t.Fatalf("rendered async questions differ from %s:\n%s", baseline, rendered)
	}
}
