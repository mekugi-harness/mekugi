//go:build codex_e2e

package launch

import (
	"bytes"
	"io"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/charmbracelet/x/vt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/connector"
)

func TestWaitingEditsAndPermissionsThroughNativeBrowser(t *testing.T) {
	requireNativeBrowser(t)
	browser := openNativeBrowser(t)
	ctx := browser.ctx
	const token = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
	const original = "original waiting browser message"
	const edited = "edited waiting browser message"
	tokenFile := filepath.Join(shortTempDir(t), "token")
	if err := os.WriteFile(tokenFile, []byte(token+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	socket := make(chan string, 1)
	integration := appServerIntegration{controlSocket: socket}
	gate := make(chan struct{})
	provider := &appQueueProvider{requests: make(chan []byte, 8), gates: []chan struct{}{gate}}
	next := func() []byte {
		t.Helper()
		select {
		case body := <-provider.requests:
			return body
		case <-ctx.Done():
			t.Fatal(ctx.Err())
			return nil
		}
	}
	browser.registerMachine("Waiting fixture", token)
	runAppServerPreviewWith(t, provider, nil, appServerPreview{
		managedRuntime: true, integration: &integration, completedText: "Recovered after a retry.", saveBeforePrompt: true,
		environment: []string{"SHELL=/bin/bash", "CODEX_HOME=" + t.TempDir()},
		beforePrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			bridge, err := connector.New(connector.Options{SocketPath: <-socket, TokenFile: tokenFile, Origins: []string{browser.url}})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = bridge.Close() })
			remote := httptest.NewServer(bridge)
			t.Cleanup(remote.Close)
			browser.connectToThread(remote.URL)
			browser.steps(func(steps *browserSteps) {
				steps.fill("#composer-text", "draft survives settings")
				steps.waitVisible(`button[title="Permissions"]`)
				steps.clickRole("combobox", "Permissions")
				steps.clickRole("option", ":read-only")
				steps.waitFor(`document.querySelector('button[title="Permissions"]')?.textContent.includes(':read-only') && document.querySelector('#composer-text')?.value === 'draft survives settings'`)
				steps.waitHidden(`[role="listbox"][aria-label="Permissions"]`)
			})
		},
		duringTurn: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			defer func() {
				select {
				case <-gate:
				default:
					close(gate)
				}
			}()
			if !bytes.Contains(next(), []byte("Run preview fixture")) {
				t.Fatal("the native turn did not reach the provider")
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitVisible(`button[aria-label="Steer turn"]`)
				steps.resize(1120, 900)
				steps.clickRole("button", "Changes")
				steps.waitFor(`(() => {
				const form = document.querySelector('#composer-text')?.closest('form');
				const bounds = form?.getBoundingClientRect();
				const controls = [...(form?.querySelectorAll('button') ?? [])].filter(
					button => /^(Attach|Permissions|Interrupt turn|Steer turn)$/.test(button.ariaLabel ?? button.title));
				return !!document.querySelector('nav[aria-label=Threads]') &&
					[...document.querySelectorAll('aside')].some(panel => panel.textContent.includes('Saved Diff')) &&
					controls.length >= 3 && controls.every(button => {
						const box = button.getBoundingClientRect();
						return box.width > 0 && box.left >= bounds.left && box.right <= bounds.right;
					});
			})()`)
				steps.clickRole("button", "Changes")
				steps.resize(1280, 900)
				steps.clickRole("button", "Session details")
				steps.waitText("This launch")
				steps.action("page.locator(%q).focus()", `[aria-label="Session details"] summary`)
				steps.press("Enter")
				steps.waitFor(`[...document.querySelectorAll('[aria-label="Session details"] th')].some(th => th.textContent === 'Descendants') && [...document.querySelectorAll('[aria-label="Session details"] th')].some(th => th.textContent === 'Output deduplication')`)
				steps.clickRole("button", "Archive")
				steps.waitText("This will stop the current turn and archive the thread.")
				steps.clickRole("button", "Cancel")
				steps.fill("#composer-text", original)
				steps.press("Tab")
				steps.waitText(original)
				steps.clickRole("button", "Edit queued messages")
				steps.waitVisible(`[aria-label="Draft recovery"] textarea`)
				steps.fill(`[aria-label="Draft recovery"] textarea`, edited)
				steps.clickRole("button", "Save to queue")
				steps.waitText(edited)
				steps.clickRole("button", "Steer queued messages")
				steps.waitFor(`!document.querySelector('[aria-label="Queued messages"]')`)
				steps.fill("#composer-text", "/compact")
				steps.press("Tab")
				steps.waitFor(`document.querySelector('#composer-text').value.trim()==='/compact'`)
				steps.press("Tab")
				steps.waitFor(`document.querySelector('[aria-label="Queued messages"]')?.textContent.includes('/compact')`)
			})
			if len(provider.requests) != 0 {
				t.Fatal("Tab submitted compaction before the running turn reached idle")
			}
			close(gate)
			for {
				body := next()
				if bytes.Contains(body, []byte(original)) {
					t.Fatal("the pre-edit message reached the model")
				}
				if bytes.Contains(body, []byte(edited)) {
					break
				}
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitText("Context reset")
			})
			next() // The successful compact continues even when no fresh draft is waiting.
			browser.steps(func(steps *browserSteps) {
				steps.waitFor(`!document.querySelector('[aria-label="Queued messages"]') &&
				![...document.querySelectorAll('[data-entry]')].some(row=>row.textContent.trim().endsWith('/compact'))`)
			})
		},
		afterPrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			const scroller = `document.querySelector('[aria-label="Side answer"] .overflow-y-auto')`
			paragraphs := strings.Repeat("\n\nSide question context for the separate answer.", 16)
			for _, question := range []string{"What is a separate answer?", "A distinct follow-up?"} {
				browser.steps(func(steps *browserSteps) {
					steps.fill("#composer-text", "/btw "+question+paragraphs)
					steps.press("Enter")
					steps.waitFor(`(() => { const dock = document.querySelector('[aria-label="Side answer"]'); return dock?.textContent.includes('` + question + `') && dock.textContent.includes('Recovered after a retry.') && !dock.textContent.includes('Answering…') && document.querySelector('#composer-text')?.value === ''; })()`)
				})
				for !bytes.Contains(next(), []byte(question)) {
				}
				if question == "What is a separate answer?" {
					browser.steps(func(steps *browserSteps) {
						steps.waitFor(`(() => { const s = ` + scroller + `; return s?.scrollTop > 0 && s.scrollHeight - s.clientHeight - s.scrollTop < 2; })()`)
						steps.evaluate(`(() => { const s = ` + scroller + `; s.scrollTop = 0; s.dispatchEvent(new Event('scroll')); })()`)
					})
				} else {
					browser.steps(func(steps *browserSteps) {
						steps.waitFor(scroller + `?.scrollTop === 0`)
					})
				}
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitFor(`document.querySelector('[aria-label="Side answer"]')?.textContent.includes('What is a separate answer?') && document.querySelector('[aria-label="Side answer"]')?.textContent.includes('Recovered after a retry.') && document.querySelectorAll('nav[aria-label="Threads"] li a').length === 1 && ![...document.querySelectorAll('[data-entry]')].some(entry => entry.textContent.includes('What is a separate answer?'))`)
				steps.clickRole("button", "Close answer")
				steps.waitHidden(`[aria-label="Side answer"]`)
			})
			const sideTask = "/literal work in One-off"
			browser.steps(func(steps *browserSteps) {
				steps.fill("#composer-text", "/oneoff "+sideTask)
				steps.press("Enter")
				steps.waitFor(`document.querySelector('[role=tab][aria-selected=true]')?.textContent.trim() === 'One-off' && [...document.querySelectorAll('[data-entry]')].some(row => row.textContent.includes('` + sideTask + `'))`)
			})
			for !bytes.Contains(next(), []byte(sideTask)) {
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitFor(`!document.querySelector('button[aria-label="Steer turn"]') && ![...document.querySelectorAll('[data-entry]')].some(row => row.textContent.includes('Run preview fixture'))`)
				steps.fill("#composer-text", "separate side draft")
				steps.clickRole("tab", "Main")
				steps.waitFor(`document.querySelector('[role=tab][aria-selected=true]')?.textContent.trim() === 'Main' && document.querySelector('#composer-text')?.value === ''`)
				steps.fill("#composer-text", "separate main draft")
				steps.clickRole("tab", "One-off")
				steps.waitFor(`document.querySelector('#composer-text')?.value === 'separate side draft'`)
				steps.press("ArrowLeft")
				steps.waitFor(`document.activeElement?.textContent.trim() === 'Main' && document.querySelector('[role=tab][aria-selected=true]')?.textContent.trim() === 'One-off'`)
			})
			const replacement = "fresh replacement task"
			browser.steps(func(steps *browserSteps) {
				steps.fill("#composer-text", "/oneoff "+replacement)
				steps.press("Enter")
				steps.clickRole("button", "Cancel")
				steps.waitFor(`document.querySelector('#composer-text')?.value === '/oneoff ` + replacement + `'`)
				steps.action("page.locator(%q).focus()", "#composer-text")
				steps.press("Enter")
				steps.clickRole("button", "Replace")
				steps.waitFor(`[...document.querySelectorAll('[data-entry]')].some(row => row.textContent.includes('` + replacement + `')) && ![...document.querySelectorAll('[data-entry]')].some(row => row.textContent.includes('` + sideTask + `'))`)
			})
			for body := next(); ; body = next() {
				if bytes.Contains(body, []byte(replacement)) {
					if bytes.Contains(body, []byte(sideTask)) {
						t.Fatal("replacement inherited the earlier One-off, not Main")
					}
					break
				}
			}
			browser.steps(func(steps *browserSteps) {
				steps.clickRole("button", "Close One-off")
				steps.waitFor(`!document.querySelector('[role=tablist][aria-label=Conversation]') && document.querySelector('#composer-text')?.value === 'separate main draft' && document.querySelectorAll('nav[aria-label="Threads"] li a').length === 1`)
				steps.fill("#composer-text", "/archive")
				steps.press("Enter")
				steps.waitText("Archive thread?")
				steps.clickRole("button", "Archive")
				steps.waitFor(`!document.querySelector('nav[aria-label="Threads"] li a')`)
			})
		},
	})
}
