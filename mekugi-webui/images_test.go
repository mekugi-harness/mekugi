package webui

import (
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/internal/acpbridge"
	"github.com/mekugi-harness/mekugi/internal/connector"
)

func TestBrowserMarkdownImages(t *testing.T) {
	runBrowserAt(t, "markdown-images", setupImageConnector)
}

func setupImageConnector(t *testing.T, origin, machines string) {
	dir := t.TempDir()
	brain := filepath.Join(dir, ".gemini", "antigravity-cli", "brain", "source")
	if err := os.MkdirAll(brain, 0o700); err != nil {
		t.Fatal(err)
	}
	png, err := os.ReadFile("app/public/icon-180.png")
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(brain, "btw-proposal.png")
	if err := os.WriteFile(path, png, 0o600); err != nil {
		t.Fatal(err)
	}
	clip, err := os.ReadFile("app/stories/demo.webm")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(brain, "demo.webm"), clip, 0o600); err != nil {
		t.Fatal(err)
	}
	fixture, err := filepath.Abs("testdata/browser/image-agent.mjs")
	if err != nil {
		t.Fatal(err)
	}
	cwd, err := filepath.Abs("app/public")
	if err != nil {
		t.Fatal(err)
	}
	bridge, err := acpbridge.New(acpbridge.Config{Agents: []acpbridge.AgentConfig{{
		ID: "review", Label: "Antigravity", Kind: "agy", DefaultCwd: cwd,
		Command: "node", Args: []string{fixture, path, cwd, "--gemini-dir", filepath.Join(dir, ".gemini")},
	}}})
	if err != nil {
		t.Fatal(err)
	}
	token := filepath.Join(dir, "private", "token")
	c, err := connector.New(connector.Options{
		SocketPath: filepath.Join(dir, "control.sock"), TokenFile: token,
		Origins: []string{origin}, ACPBridge: bridge,
	})
	if err != nil {
		_ = bridge.Close()
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	server := httptest.NewServer(c)
	t.Cleanup(server.Close)
	data, err := os.ReadFile(token)
	if err != nil {
		t.Fatal(err)
	}
	_, err = newMachineStore(machines).upsert(Machine{
		ID: "demo", Label: "Demo", Endpoint: server.URL, Token: strings.TrimSpace(string(data)),
	})
	if err != nil {
		t.Fatal(err)
	}
}
