//go:build codex_e2e

package launch

import (
	"bytes"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"testing"

	"github.com/charmbracelet/x/vt"
	"github.com/mekugi-harness/mekugi/internal/connector"
)

// Approve in the browser and authenticate from either attached client.
// No privileged command is executed.
func TestShellGuardBrowserAndTerminalNativeCodex(t *testing.T) {
	requireNativeBrowser(t)
	for _, client := range []string{"browser", "terminal"} {
		t.Run(client, func(t *testing.T) {
			testShellGuardAuthentication(t, client)
		})
	}
}

func testShellGuardAuthentication(t *testing.T, client string) {
	browser := openNativeBrowser(t)
	badge := func(label string) {
		t.Helper()
		expression := `[...document.querySelectorAll('[data-slot=badge]')].some(el => el.textContent.trim() === ` + strconv.Quote(label) + `)`
		browser.steps(func(steps *browserSteps) {
			steps.waitFor(expression)
		})
		t.Logf("Rendered browser activity badge %q", label)
	}
	const token = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
	tokenFile := filepath.Join(shortTempDir(t), "token")
	if err := os.WriteFile(tokenFile, []byte(token+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	browser.registerMachine("Guard", token)

	const secret = "1fixture-only-value"
	fakeSudo := filepath.Join(t.TempDir(), "sudo")
	if err := os.WriteFile(fakeSudo, []byte("#!/bin/bash\n[[ $1 == -A && $(\"$SUDO_ASKPASS\") == "+secret+" ]] && printf AUTHENTICATED"), 0700); err != nil {
		t.Fatal(err)
	}
	socket := make(chan string, 1)
	integration := appServerIntegration{controlSocket: socket}
	codexHome := t.TempDir()
	provider := &toolFrontendCodexProvider{
		program:  `const result = await tools.exec_command({cmd:` + strconv.Quote(quoteShellWord(fakeSudo)+" id") + `,shell:"/bin/bash",login:false}); text(result.output);`,
		expected: []string{"AUTHENTICATED"}, finalText: "Recovered after a retry.",
		observeRequest: func(body []byte, _ http.Header) error {
			if bytes.Contains(body, []byte(secret)) {
				return errors.New("password appeared in a model request")
			}
			return nil
		},
	}
	runAppServerPreviewWith(t, provider, nil, appServerPreview{
		managedRuntime: true, integration: &integration, environment: []string{"SHELL=/bin/bash", "CODEX_HOME=" + codexHome},
		// Test the native guard independently of the Linux network sandbox,
		// which denies connections to Unix sockets.
		codexArgs:     []string{"-c", `sandbox_mode="danger-full-access"`},
		completedText: provider.finalText, saveBeforePrompt: true,
		beforePrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			bridge, err := connector.New(connector.Options{SocketPath: <-socket, TokenFile: tokenFile, Origins: []string{browser.url}})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = bridge.Close() })
			remote := httptest.NewServer(bridge)
			t.Cleanup(remote.Close)
			browser.connectToThread(remote.URL)
		},
		duringTurn: func(t *testing.T, outer io.Writer, await func(string), _ func(func(string) bool), _ *vt.Emulator) {
			await("Approve guarded shell command")
			browser.steps(func(steps *browserSteps) {
				steps.waitText("Approve guarded shell action")
			})
			badge("Pending Approval")
			browser.steps(func(steps *browserSteps) {
				steps.clickRole("button", "Allow once")
			})
			await("Enter sudo password")
			badge("Approved")
			browser.steps(func(steps *browserSteps) {
				steps.waitVisible("[data-prompt] input[type=password]")
				if client == "browser" {
					steps.fillLabel("Password", "discard on reload")
					steps.action("page.reload()")
					steps.waitFor(`document.querySelector('[data-prompt] input[type=password]')?.value === ""`)
					steps.fillLabel("Password", secret)
					steps.clickRole("button", "Authenticate")
				}
			})
			if client == "terminal" {
				if _, err := io.WriteString(outer, secret+"\r"); err != nil {
					t.Fatal(err)
				}
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitText(provider.finalText)
				steps.waitHidden("[data-prompt] input[type=password]")
				steps.action("page.reload()")
			})
			badge("Approved")
		},
	})
	rollouts, err := filepath.Glob(filepath.Join(codexHome, "sessions", "*", "*", "*", "rollout-*.jsonl"))
	if err != nil || len(rollouts) == 0 {
		t.Fatalf("missing native rollout: %v", err)
	}
	for _, path := range rollouts {
		data, err := os.ReadFile(path)
		if err != nil || bytes.Contains(data, []byte(secret)) {
			t.Fatalf("invalid private rollout: %v", err)
		}
	}
}
