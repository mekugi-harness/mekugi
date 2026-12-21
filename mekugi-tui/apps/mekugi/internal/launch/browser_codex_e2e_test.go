//go:build codex_e2e

package launch

import (
	"context"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-webui"
)

const nativeBrowserTimeout = 90 * time.Second

type nativeBrowser struct {
	t       *testing.T
	url     string
	ctx     context.Context
	command func(context.Context, ...string) *exec.Cmd
}

func requireNativeBrowser(t *testing.T) {
	t.Helper()
	if os.Getenv("MEKUGI_TEST_WEBUI_BROWSER") != "1" {
		t.Skip("set MEKUGI_TEST_WEBUI_BROWSER=1 after just webui")
	}
}

func openNativeBrowser(t *testing.T) nativeBrowser {
	t.Helper()
	playwright, err := filepath.Abs("../../../../../mekugi-webui/app/node_modules/.bin/playwright")
	if err != nil {
		t.Fatal(err)
	}
	page := httptest.NewServer(webui.NewHandler(webui.Options{}))
	t.Cleanup(page.Close)
	workspace := t.TempDir()
	port := strings.TrimPrefix(page.Listener.Addr().String(), "127.0.0.1:")
	session := "-s=mekugi-native-" + port
	command := func(ctx context.Context, args ...string) *exec.Cmd {
		cmd := exec.CommandContext(ctx, playwright, append([]string{"cli", session}, args...)...)
		cmd.Dir = workspace
		return cmd
	}
	ctx, cancel := context.WithTimeout(t.Context(), nativeBrowserTimeout)
	t.Cleanup(cancel)
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = command(ctx, "close").Run()
	})
	browser := nativeBrowser{t: t, url: page.URL, ctx: ctx, command: command}
	browser.run("open", "--browser=chromium", page.URL)
	return browser
}

func (b nativeBrowser) run(args ...string) {
	b.t.Helper()
	out, err := b.command(b.ctx, args...).CombinedOutput()
	if err != nil || strings.Contains(string(out), "### Error") {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		snapshot, _ := b.command(ctx, "snapshot").CombinedOutput()
		b.t.Fatalf("playwright %s: %v\n%s\n%s", args[0], err, out, snapshot)
	}
}

func (b nativeBrowser) runCode(code string) {
	b.t.Helper()
	b.run("run-code", code)
}

// Execute contiguous browser actions in one CLI call. Go controls the
// boundaries where a fixture must observe the provider, terminal, or files.
func (b nativeBrowser) steps(build func(*browserSteps)) {
	b.t.Helper()
	var steps browserSteps
	build(&steps)
	b.runCode(`async page => {
		const step = async (name, action) => {
			try { await action(); }
			catch (error) { throw new Error(name + "\n" + error.message); }
		};
		` + steps.code.String() + "}")
}

type browserSteps struct {
	code strings.Builder
}

func (b *browserSteps) action(format string, args ...any) {
	expression := fmt.Sprintf(format, args...)
	fmt.Fprintf(&b.code, "await step(%q, () => %s);\n", expression, expression)
}

func (b *browserSteps) fill(selector, value string) {
	b.action("page.locator(%q).fill(%q)", selector, value)
}

func (b *browserSteps) fillLabel(label, value string) {
	b.action("page.getByLabel(%q).fill(%q)", label, value)
}

func (b *browserSteps) click(selector string) {
	b.action("page.locator(%q).click()", selector)
}

func (b *browserSteps) clickRole(role, name string) {
	b.action("page.getByRole(%q, { name: %q, exact: true }).click()", role, name)
}

func (b *browserSteps) press(key string) {
	b.action("page.keyboard.press(%q)", key)
}

func (b *browserSteps) waitVisible(selector string) {
	b.action("page.locator(%q).first().waitFor()", selector)
}

func (b *browserSteps) waitHidden(selector string) {
	b.action("page.locator(%q).first().waitFor({ state: 'hidden' })", selector)
}

func (b *browserSteps) waitText(value string) {
	b.action("page.getByText(%q).first().waitFor()", value)
}

func (b *browserSteps) waitFor(expression string) {
	b.action("page.waitForFunction(() => (%s), undefined, { timeout: 10000 })", expression)
}

func (b *browserSteps) evaluate(expression string) {
	b.action("page.evaluate(() => (%s))", expression)
}

func (b *browserSteps) resize(width, height int) {
	b.action("page.setViewportSize({ width: %d, height: %d })", width, height)
}

func (b nativeBrowser) registerMachine(name, token string) {
	b.t.Helper()
	b.runCode(fmt.Sprintf(`async page => {
		await page.setViewportSize({ width: 1280, height: 900 });
		await page.getByLabel("Machine name").fill(%q);
		await page.getByLabel("Access token").fill(%q);
	}`, name, token))
}

func (b nativeBrowser) connectToThread(url string) {
	b.t.Helper()
	b.runCode(fmt.Sprintf(`async page => {
		await page.getByLabel("Connector URL").fill(%q);
		await page.getByRole("button", { name: "Connect", exact: true }).click();
		await page.getByRole("navigation", { name: "Threads" }).getByRole("link").click();
		await page.locator("#composer-text").waitFor();
	}`, url))
}
