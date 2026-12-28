//go:build codex_e2e && e2e

package launch

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"

	"github.com/creack/pty/v2"
)

const intelligentUIPrompt = "CI: Build 10→13s, Tests 8→9s, Lint 20→19s. One mekugi-ui: " +
	"Threshold slider 0-50% step 5 start 10%, count at/above it, filtered % change bar chart " +
	"and table (name,before,after,%). One short sentence. No tools or follow-ups."

// Run once per model with a separate output directory. The browser attaches to
// the terminal's only thread after completion, without replaying the prompt.
func TestIntelligentUILiveOpenAI(t *testing.T) {
	requireNativeBrowser(t)
	dir := os.Getenv("MEKUGI_INTELLIGENT_UI_DIR")
	if dir == "" {
		t.Skip("set MEKUGI_INTELLIGENT_UI_DIR to capture a live model run")
	}
	if !filepath.IsAbs(dir) {
		t.Fatal("MEKUGI_INTELLIGENT_UI_DIR must be absolute")
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if items, err := os.ReadDir(dir); err != nil {
		t.Fatal(err)
	} else if len(items) != 0 {
		t.Fatal("use an empty capture directory for each model run")
	}
	model := strings.TrimSpace(os.Getenv("MEKUGI_E2E_MODEL"))
	if model == "" {
		t.Fatal("MEKUGI_E2E_MODEL must be set")
	}
	t.Setenv("XDG_STATE_HOME", t.TempDir())
	traceRoot, workspace := t.TempDir(), t.TempDir()
	environment := liveOpenAIEnvironment(t, traceRoot)
	// Read the trace after server shutdown, including on a malformed answer.
	t.Cleanup(func() {
		samples := readLiveInferences(t, traceRoot)
		for _, sample := range samples {
			actual := e2eStringField(sample.Fields, "model")
			t.Logf("provider=%s model=%s input=%d cached=%d", sample.Provider, actual, sample.InputTokens, sample.CachedTokens)
			if sample.Provider != "OpenAI" || actual != model || !sample.contains(intelligentUIPrompt) {
				t.Errorf("expected the comparison prompt on %s", model)
			}
		}
		if len(samples) != 1 {
			t.Errorf("expected a single inference, got %d", len(samples))
		}
	})
	terminal := startAppResumeTerminalWithIntegration(t, func(ctx context.Context) *exec.Cmd {
		cmd := exec.CommandContext(ctx, "mekugi-app-server", "-c", fmt.Sprintf("model=%q", model),
			"-c", `model_provider="openai"`, "-c", "features.plugins=false", "-c", `model_reasoning_effort="low"`)
		cmd.Env, cmd.Dir = environment, workspace
		return cmd
	}, "", appServerIntegration{timeout: 4 * time.Minute})
	const cols, rows = 132, 31
	if err := pty.Setsize(terminal.outer, &pty.Winsize{Cols: cols, Rows: rows}); err != nil {
		t.Fatal(err)
	}
	terminal.screen.Resize(cols, rows)
	terminal.awaitReady()
	start := time.Now()
	terminal.send(intelligentUIPrompt + "\r")
	terminal.awaitStatus("Completed")
	t.Logf("model=%s prompt to completion=%s captures=%s", model, time.Since(start), dir)

	browser := openNativeBrowser(t)
	connectNativeBrowser(t, browser, terminal.socket)
	// Preserve both actual answers even when a model omits the control.
	captureIntelligentTerminal(t, browser, terminal, filepath.Join(dir, "tui.png"))
	browser.runCode(fmt.Sprintf(`async connected => {
		const page = await connected.context().browser().newPage({
			viewport: {width: 1366, height: 850}, deviceScaleFactor: 2,
		});
		try {
			await page.goto(connected.url());
			await page.locator("article:is([data-kind=assistant], [data-kind=final])").last().waitFor();
			await page.evaluate(() => document.fonts.ready);
			await page.screenshot({path: %q, animations: "disabled"});
			const ui = page.locator("[data-intelligent-ui]");
			const slider = ui.getByRole("slider");
			if (await slider.count() !== 1 || await slider.inputValue() !== "10")
				throw new Error("Expected one threshold slider starting at 10");
			const columns = await ui.getByRole("columnheader").allTextContents();
			if (columns.length !== 4 || !/name|job|check/i.test(columns[0]) ||
				!/before/i.test(columns[1]) || !/after/i.test(columns[2]) ||
				!/%%|pct|change|delta|Δ/i.test(columns[3]))
				throw new Error("Expected name, before, after, change in order: " + columns);
			const rows = ui.getByRole("row");
			const initial = await rows.allTextContents();
			if (!initial.some(r => r.includes("Build")) || !initial.some(r => r.includes("Tests")) ||
				initial.some(r => r.includes("Lint"))) throw new Error("Expected Build and Tests at 10");
			await slider.press("ArrowRight");
			await page.screenshot({path: %q, animations: "disabled"});
			const changed = await rows.allTextContents();
			if (await slider.inputValue() !== "15" || !changed.some(r => r.includes("Build")) ||
				changed.some(r => /Tests|Lint/.test(r))) throw new Error("Expected Build alone at 15");
		} finally {
			await page.close();
		}
	}`, filepath.Join(dir, "webui.png"), filepath.Join(dir, "webui-after.png")))
	headers := regexp.MustCompile(`(?im)\|[^|\n]*(name|job|check)[^|\n]*\|[^|\n]*before[^|\n]*\|[^|\n]*after[^|\n]*\|[^|\n]*(%|pct|change|delta|Δ)[^|\n]*\|`)
	if !headers.MatchString(terminal.screen.String()) {
		t.Error("expected name, before, after, change columns in that order in the terminal")
	}
	buildRow := regexp.MustCompile(`(?m)\|[^\n]*\bBuild\b[^\n]*\|`)
	testsRow := regexp.MustCompile(`(?m)\|[^\n]*\bTests\b[^\n]*\|`)
	if screen := terminal.screen.String(); !buildRow.MatchString(screen) || !testsRow.MatchString(screen) {
		t.Error("expected Build and Tests in the initial terminal table")
	}
	terminal.send("\x1bi\x1b[C") // Alt+i, Right
	terminal.awaitMatch("threshold 15", regexp.MustCompile(`› [^\n]*\b15\b`).MatchString)
	captureIntelligentTerminal(t, browser, terminal, filepath.Join(dir, "tui-after.png"))
	if screen := terminal.screen.String(); !buildRow.MatchString(screen) || testsRow.MatchString(screen) {
		t.Error("expected Build alone in the filtered terminal table")
	}
}

// Render the live PTY emulator's styled screen in xterm, not a new application
// frame assembled from the response. No terminal content enters the WebUI.
func captureIntelligentTerminal(t *testing.T, browser nativeBrowser, terminal *appResumeTerminal, path string) {
	t.Helper()
	xterm, err := filepath.Abs("../../../../../mekugi-webui/app/node_modules/@xterm/xterm")
	if err != nil {
		t.Fatal(err)
	}
	browser.runCode(fmt.Sprintf(`async page => {
		const term = await page.context().browser().newPage({
			viewport: {width: 1366, height: 850}, deviceScaleFactor: 2,
		});
		try {
			await term.addStyleTag({path: %q});
			await term.addScriptTag({path: %q});
			await term.evaluate(async ({cols, rows, frame}) => {
				const emulator = new Terminal({
					cols, rows, scrollback: 0, convertEol: true, disableStdin: true,
					fontSize: 16, fontFamily: "monospace", lineHeight: 1.2,
					theme: {background: "#111318", foreground: "#e4e6eb"},
				});
				emulator.open(document.body);
				await new Promise(resolve => emulator.write(frame + "\x1b[?25l", resolve));
			}, {cols: %d, rows: %d, frame: %q});
			await term.waitForFunction(() => document.querySelector(".xterm-rows")?.textContent.includes("Main •"));
			await term.locator(".xterm-screen").screenshot({path: %q});
		} finally {
			await term.close();
		}
	}`, filepath.Join(xterm, "css/xterm.css"),
		filepath.Join(xterm, "lib/xterm.js"), terminal.screen.Width(), terminal.screen.Height(),
		terminal.screen.Render(), path))
}
