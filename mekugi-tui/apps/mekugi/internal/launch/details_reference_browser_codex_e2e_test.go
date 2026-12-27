//go:build codex_e2e

package launch

import (
	"context"
	"crypto/sha256"
	"encoding/json/v2"
	"fmt"
	"image"
	"image/png"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/vt"
	"github.com/mekugi-harness/mekugi/internal/connector"
)

func TestDetailLinksAndReferenceThroughNativeBrowser(t *testing.T) {
	requireNativeBrowser(t)
	browser := openNativeBrowser(t)
	ctx := browser.ctx
	const token = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
	tokenFile := filepath.Join(shortTempDir(t), "token")
	if err := os.WriteFile(tokenFile, []byte(token+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	workspace := t.TempDir()
	if err := os.WriteFile(filepath.Join(workspace, "notes.md"), []byte("first\nfile range line\nthird\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(workspace, "not-an-image.png"), []byte("still text\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(workspace, ".ignore"), []byte("not-an-image.png\n"), 0600); err != nil {
		t.Fatal(err)
	}
	skill := filepath.Join(workspace, ".agents", "skills", "fixture-helper")
	if err := os.MkdirAll(filepath.Join(skill, "agents"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(skill, "SKILL.md"), []byte("---\nname: fixture-helper\ndescription: A browser fixture skill\n---\n\nFixture instructions sentinel.\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(skill, "agents", "openai.yaml"), []byte("interface:\n  display_name: Fixture helper\n"), 0600); err != nil {
		t.Fatal(err)
	}
	file, err := os.Create(filepath.Join(workspace, "image-without-extension"))
	if err != nil {
		t.Fatal(err)
	}
	err = png.Encode(file, image.NewRGBA(image.Rect(0, 0, 2, 2)))
	closeErr := file.Close()
	if err != nil || closeErr != nil {
		t.Fatalf("write fixture image: %v; close: %v", err, closeErr)
	}
	imageUpload := filepath.Join(t.TempDir(), "browser-image.png")
	pixels, err := os.ReadFile(file.Name())
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(imageUpload, pixels, 0600); err != nil {
		t.Fatal(err)
	}
	connect := make(chan string, 1)
	integration := appServerIntegration{controlSocket: connect, timeout: nativeBrowserTimeout}
	const uploadContent = "UTF-8 upload Ω sentinel."
	upload := filepath.Join(t.TempDir(), "browser-upload.txt")
	if err := os.WriteFile(upload, []byte(uploadContent), 0600); err != nil {
		t.Fatal(err)
	}
	quoted := make(chan struct{}, 1)
	created := make(chan string, 1)
	codexHome := shortTempDir(t)
	var native *nativeAppServerWire
	oneOffThread := make(chan string, 1)
	const oneOffTask = "Check the One-off file link."
	provider := &toolFrontendCodexProvider{
		program: `const r = await tools.exec_command({cmd:"for i in $(seq 1 160); do printf 'native run line %s\\n' \"$i\"; done; cat notes.md",shell:"/bin/bash",login:false});
text(r.event_call_id); text(r.output);
await tools.exec_command({cmd:"sleep 81",shell:"/bin/bash",login:false,background:true});
await tools.exec_command({cmd:"sleep 82",shell:"/bin/bash",login:false,background:true});`,
		expected:   []string{"native run line 160"},
		prediction: "Could you explain the workspace notes?",
	}
	runID := regexp.MustCompile(`exec-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}`)
	provider.observeRequest = func(body []byte, headers http.Header) error {
		if id := runID.Find(body); len(id) > 0 && !strings.Contains(provider.finalText, "Workspace notes") {
			provider.finalText = fmt.Sprintf("Reference me. [Workspace notes](notes.md#L2) [Run output](mekugi:run/%s#L130-L132) [Unavailable output](mekugi:run/%s#L900)", id, id)
		}
		if wire := string(body); strings.Contains(wire, "Check references") &&
			strings.Contains(wire, "User selections:") && strings.Contains(wire, "file range line") &&
			strings.Contains(wire, "Reference me.") && strings.Contains(wire, "Fixture instructions sentinel.") &&
			strings.Contains(wire, "browser-upload.txt") && strings.Contains(wire, uploadContent) {
			select {
			case quoted <- struct{}{}:
			default:
			}
		}
		if strings.Contains(string(body), "First browser message.") {
			select {
			case created <- headers.Get(fixtureThreadIDHeader):
			default:
			}
		}
		if strings.Contains(string(body), oneOffTask) {
			metadata, _ := fixtureTurnMetadata(headers)
			select {
			case oneOffThread <- metadata.ThreadID:
			default:
			}
		}
		return nil
	}
	browser.registerMachine("Details fixture", token)
	runAppServerPreviewWith(t, provider, nil, appServerPreview{
		managedRuntime: true, chatgptAuth: true, integration: &integration, workspace: workspace,
		completedText: "Reference me.", saveBeforePrompt: true,
		environment: []string{"SHELL=/bin/bash", "CODEX_HOME=" + codexHome, "TMPDIR=" + shortTempDir(t)},
		beforePrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			socket := <-connect
			var err error
			native, err = dialNativeAppServer(ctx, socket)
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = native.Close() })
			bridge, err := connector.New(connector.Options{SocketPath: socket, TokenFile: tokenFile, Origins: []string{browser.url}})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = bridge.Close() })
			remote := httptest.NewServer(bridge)
			t.Cleanup(remote.Close)
			browser.connectToThread(remote.URL)
		},
		afterPrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			const beforeImage = "Some words before [Image literal.png] "
			const imagePlaceholder = "[Image image-without-extension]"
			browser.steps(func(steps *browserSteps) {
				steps.waitText("Workspace notes")
				steps.waitFor(`[...document.querySelectorAll('[data-entry]')].some(entry =>
				!entry.textContent.includes('native run line 160') &&
				[...entry.querySelectorAll('[data-ai-element="tool"]')].some(row =>
					row.querySelector('[data-slot="trace-title"]')?.textContent.trim() === 'Read' &&
					row.querySelector('code')?.textContent.trim() === 'notes.md'))`)
				setBrowserViewport(t, steps, 360, 800)
				steps.clickRole("button", "Session details")
				steps.waitFor(fmt.Sprintf(`(() => {
				const panel = document.querySelector('[aria-label="Session details"]:not(button)');
				const path = [...(panel?.querySelectorAll('span[title]') ?? [])].find(node => node.title === %q);
				if (!path || path.textContent !== path.title) return false;
				const box = panel.getBoundingClientRect();
				const value = path.getBoundingClientRect();
				return box.left >= 0 && box.right <= innerWidth && value.width > 0 &&
					value.left >= box.left && value.right <= box.right &&
					panel.scrollWidth <= panel.clientWidth + 1;
			})()`, workspace))
				steps.waitFor(`(() => {
				const labels = [...document.querySelectorAll('[aria-label="Session details"] dt')];
				const count = (label) => labels.find(node => node.textContent === label)
					?.nextElementSibling?.textContent;
				const input = count("Input tokens");
				return input === "20+" && count("Cached input tokens") === "0+" &&
					count("Uncached input tokens") === "20+";
			})()`)
				steps.press("Escape")
				steps.waitFor(`document.querySelector('button[aria-label="Session details"]')?.getAttribute('aria-expanded') === 'false'`)
				setBrowserViewport(t, steps, 1280, 900)
				steps.waitVisible(`[aria-label="Active processes"] button[aria-label="Stop sleep 81"]`)
				steps.waitVisible(`[aria-label="Active processes"] button[aria-label="Stop sleep 82"]`)
				checkComposerPresets(t, steps)
				steps.fill("#composer-text", "/ps")
				steps.press("Enter")
				steps.waitText("Active processes appear above the composer.")
				steps.clickRole("button", "Stop sleep 81")
				steps.waitFor(`!document.querySelector('[aria-label="Stop sleep 81"]') && !!document.querySelector('[aria-label="Stop sleep 82"]')`)
				steps.clickRole("button", "Stop sleep 82")
				steps.waitFor(`!document.querySelector('[aria-label="Active processes"]')`)
				steps.fill("#composer-text", "/oneoff "+oneOffTask)
				steps.press("Enter")
				steps.waitFor(`document.querySelector('[role=tab][aria-selected=true]')?.textContent.trim() === 'One-off'`)
			})
			var scopedThread string
			select {
			case scopedThread = <-oneOffThread:
				if scopedThread == "" {
					t.Fatal("the One-off provider request had no thread identity")
				}
			case <-ctx.Done():
				t.Fatal("the One-off provider request did not arrive")
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitText("Workspace notes")
				steps.evaluate(`(() => {
				const fetch = window.fetch;
				window.fetch = (...args) => {
					if (String(args[0]).endsWith('/api/resources/file')) {
						document.body.dataset.checkedFileThread = JSON.parse(args[1].body).thread;
						window.fetch = fetch;
					}
					return fetch(...args);
				};
			})()`)
				steps.clickRole("link", "Workspace notes")
				steps.waitFor(fmt.Sprintf(`document.body.dataset.checkedFileThread === %q &&
				document.querySelector('#activity-details mark')?.textContent?.trim() === 'file range line'`, scopedThread))
				steps.clickRole("button", "Close details")
				steps.clickRole("button", "Close One-off")
				steps.waitFor(`!document.querySelector('[role=tablist][aria-label=Conversation]')`)
				steps.fill("#composer-text", "Keep typing")
				steps.evaluate(`(() => {
				const clipboardData = new DataTransfer();
				clipboardData.items.add(new File(["note"], "pasted.txt", { type: "text/plain" }));
				document.querySelector('#composer-text').dispatchEvent(
					new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }),
				);
			})()`)
				steps.waitFor(`document.activeElement?.id === 'composer-text' &&
				document.activeElement.querySelector('[data-draft-attachment]')?.textContent === '[File pasted.txt]'`)
				steps.clickRole("button", "Remove pasted.txt")
				steps.fill("#composer-text", "@!not-an-image")
				steps.waitVisible("[aria-label=Files] [role=option]")
				steps.clickRole("option", "not-an-image.png")
				steps.waitFor(`document.querySelector('#composer-text')?.textContent === "@'not-an-image.png' " && document.querySelector('#composer-text [data-draft-attachment]')?.classList.contains('text-positive') && document.querySelector('[aria-label="Attachments"] li')?.textContent.includes('not-an-image.png') && !document.querySelector('[aria-label="Attachments"] img')`)
				steps.clickRole("button", "Remove not-an-image.png")
				steps.fill("#composer-text", beforeImage)
				steps.clickRole("button", "Attach")
				steps.clickRole("menuitem", "Attach path on Details fixture")
				steps.fill("#attach-path", "image-without-extension")
				steps.clickRole("button", "Attach path")
				checkDraftImageToken(steps, "#composer-text", beforeImage, imagePlaceholder)
				steps.waitFor(`document.querySelector('[aria-label="Attachments"] img')?.naturalWidth === 2`)
				setBrowserViewport(t, steps, 390, 844)
				steps.waitFor(`(() => {
				const field = document.querySelector('#composer-text');
				const image = field?.querySelector('[data-draft-attachment]');
				if (!image) return false;
				const start = new Range();
				start.setStart(image.previousSibling, 0);
				start.setEnd(image.previousSibling, 1);
				const label = new Range();
				label.selectNodeContents(image);
				return label.getClientRects().length === 1 &&
					image.getBoundingClientRect().top > start.getBoundingClientRect().top + 10 &&
					image.getBoundingClientRect().right <= field.getBoundingClientRect().right;
			})()`)
				steps.evaluate(`(() => {
				const field = document.querySelector('#composer-text');
				field.focus();
				const image = field.querySelector('[data-draft-attachment]');
				document.getSelection().collapse(image.nextSibling, 0);
			})()`)
				steps.press("Shift+ArrowLeft")
				steps.waitFor(fmt.Sprintf(`document.getSelection().toString() === %q`, imagePlaceholder))
				steps.press("Backspace")
				steps.waitFor(fmt.Sprintf(`document.querySelector('#composer-text').textContent === %q &&
				!document.querySelector('[aria-label="Attachments"]')`, beforeImage+" "))
				steps.press("Control+z")
				checkDraftImageToken(steps, "#composer-text", beforeImage, imagePlaceholder)
				setBrowserViewport(t, steps, 1280, 900)
				steps.clickRole("button", "Remove image-without-extension")
				steps.fill("#composer-text", "")
				steps.clickRole("link", "Workspace notes")
				steps.waitFor(`document.querySelector('#activity-details mark')?.textContent?.trim() === 'file range line'`)
				steps.evaluate(`(() => { const r = new Range(); r.selectNodeContents(document.querySelector('#activity-details mark')); document.getSelection().removeAllRanges(); document.getSelection().addRange(r); })()`)
				steps.waitFor(`[...document.querySelectorAll('#activity-details button')].some(button => button.textContent.trim() === 'Reference')`)
				steps.clickRole("button", "Reference")
				steps.waitFor(`document.querySelector('#composer-text').textContent === '[Selected dialog] ' && !document.querySelector('[aria-label="Attachments"]')`)
				steps.clickRole("button", "Close details")
				steps.waitHidden("#activity-details")
				steps.evaluate(`(() => { const text = [...document.querySelectorAll('[data-entry] .prose p')].find(p => p.textContent.startsWith('Reference me.')).firstChild; const r = new Range(); r.setStart(text, 0); r.setEnd(text, 'Reference me.'.length); document.getSelection().removeAllRanges(); document.getSelection().addRange(r); })()`)
				steps.waitFor(`[...document.querySelectorAll('button')].some(button => button.textContent.trim() === 'Reference')`)
				steps.clickRole("button", "Reference")
				steps.waitFor(`document.querySelector('#composer-text').textContent === '[Selected dialog] [Selected message] ' && !document.querySelector('[aria-label="Attachments"]')`)
				steps.clickRole("link", "Run output")
				steps.waitFor(`document.querySelector('#activity-details')?.textContent.includes('Batch')`)
				steps.waitFor(`(() => { const mark = document.querySelector('#activity-details mark'); if (mark?.textContent !== 'native run line 130\nnative run line 131\nnative run line 132') return false; const r = mark.getBoundingClientRect(); const pane = document.querySelector('#activity-details > .overflow-y-auto'); return pane.scrollTop > 0 && r.top >= pane.getBoundingClientRect().top && r.bottom <= pane.getBoundingClientRect().bottom; })()`)
				steps.clickRole("button", "Close details")
				steps.clickRole("link", "Unavailable output")
				steps.waitText("The referenced output lines are unavailable.")
				steps.clickRole("button", "Close details")
				steps.fill("#composer-text", "[Selected dialog] [Selected message] Check references $fixture")
				steps.waitVisible(`[aria-label="Skills and presets"] [role=option]`)
				steps.action("page.getByRole(%q, { name: %q }).click()", "option", "Fixture helper")
				steps.waitFor(`document.querySelector('#composer-text').textContent.endsWith('$fixture-helper ')`)
				steps.action("page.locator(%q).setInputFiles(%q)", `input[aria-label="Upload files"]`, upload)
				steps.waitFor(`document.querySelector('#composer-text').textContent.endsWith('[File browser-upload.txt] ') && document.querySelector('[aria-label="Attachments"] li')?.textContent.includes('browser-upload.txt')`)
				steps.press("Enter")
				steps.waitFor(`Array.from(document.querySelectorAll('[data-entry]')).some(row => row.textContent.includes('Check references') && row.textContent.includes('[File browser-upload.txt]') && !row.textContent.includes('User selections:') && !row.textContent.includes('UTF-8 upload Ω sentinel.'))`)
			})
			select {
			case <-quoted:
			case <-ctx.Done():
				t.Fatal("provider did not receive both references, the selected skill, and the text upload")
			}
			shellOutput := filepath.Join(workspace, "queued-shell.txt")
			browser.steps(func(steps *browserSteps) {
				steps.fill("#composer-text", "!printf queued > '"+strings.ReplaceAll(shellOutput, "'", "'\\''")+"'")
				steps.press("Tab")
			})
			timer := time.NewTicker(25 * time.Millisecond)
			defer timer.Stop()
			for {
				if contents, _ := os.ReadFile(shellOutput); string(contents) == "queued" {
					break
				}
				select {
				case <-timer.C:
				case <-ctx.Done():
					t.Fatal("Tab did not run the native queued shell draft")
				}
			}
			manualWorkspace := t.TempDir()
			browser.steps(func(steps *browserSteps) {
				steps.clickRole("button", "New thread")
				steps.waitFor(fmt.Sprintf(`document.querySelector('button[title=%s]') !== null`, fmt.Sprintf("%q", workspace)))
				steps.click(fmt.Sprintf("button[title=%q]", workspace))
				steps.waitFor(fmt.Sprintf(`document.querySelector('input[aria-label="Workspace path"]')?.value === %q`, workspace))
				steps.fillLabel("Workspace path", manualWorkspace)
				steps.press("Enter")
				steps.waitVisible(fmt.Sprintf("button[title=%q]", manualWorkspace))
				steps.fill("#new-text", "First browser message.")
				steps.action("page.locator(%q).setInputFiles(%q)", `input[type="file"]`, imageUpload)
				checkDraftImageToken(steps, "#new-text", "First browser message. ", "[Image browser-image.png]")
				steps.clickRole("button", "Start thread")
			})
			var manualThread string
			select {
			case manualThread = <-created:
				if manualThread == "" {
					t.Fatal("the browser's new thread had no request identity")
				}
			case <-time.After(8 * time.Second):
				t.Fatal("the browser's new thread did not submit its first message")
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitFor(`[...document.querySelectorAll('[data-entry]')].some(row => row.textContent.includes('First browser message.'))`)
				steps.waitFor(`[...document.querySelectorAll('[data-kind=user]')].some(row => row.textContent.includes('[Image browser-image.png]') && row.querySelector('img')?.naturalWidth === 2)`)
			})
			if err := native.Call(ctx, "thread/resume", map[string]any{
				"threadId": manualThread, "excludeTurns": true,
			}, nil); err != nil {
				t.Fatal(err)
			}
			release := filepath.Join(t.TempDir(), "release-shell")
			var retainedIndex []map[string]any
			for _, test := range []struct {
				message, path, action string
			}{
				{"Keep this browser edit", "keep.txt", "Keep edits"},
				{"Undo this browser edit", "undo.txt", "Revert edits"},
			} {
				idle := `!!document.querySelector('#composer-text[contenteditable=true]') && !document.querySelector('button[aria-label="Interrupt turn"]')`
				path := filepath.Join(manualWorkspace, test.path)
				cmd := "printf captured > '" + strings.ReplaceAll(path, "'", "'\\''") + "'"
				if test.action == "Keep edits" {
					// Hold the shell open until the browser checks live edits.
					cmd += " && for ((i=0; i<300; i++)); do if [ -f '" +
						strings.ReplaceAll(release, "'", "'\\''") +
						"' ]; then exit 0; fi; sleep 0.1; done; exit 1"
				}
				browser.steps(func(steps *browserSteps) {
					steps.waitFor(idle)
					steps.fill("#composer-text", test.message)
					steps.press("Enter")
					// The optimistic echo can appear before the turn starts.
					// Wait for its answer before creating a separate shell edit.
					steps.waitFor(fmt.Sprintf(`(() => {
						const message = [...document.querySelectorAll('[data-kind=user]')].find(row => row.textContent.includes(%q));
						return message && [...document.querySelectorAll('[data-entry] .prose p')].some(p =>
							p.textContent.startsWith('Reference me.') && (message.compareDocumentPosition(p) & Node.DOCUMENT_POSITION_FOLLOWING));
					})()`, test.message))
					steps.waitFor(idle)
					steps.fill("#composer-text", "!")
					steps.waitFor(`document.querySelector('#composer-text')?.value === '' &&
						document.querySelector('#composer-text')?.getAttribute('placeholder') === 'Shell command on Details fixture'`)
					steps.fill("#composer-text", cmd)
					if test.action == "Keep edits" {
						steps.evaluate(`(() => { const field = document.querySelector('#composer-text');
						field.setSelectionRange(1, 7); field.dispatchEvent(new Event('select')); })()`)
						steps.waitFor(`(() => { const field = document.querySelector('#composer-text');
						return field.selectionStart === 1 && field.selectionEnd === 7 &&
							!field.classList.contains('shell-highlighted'); })()`)
					}
					steps.press("Enter")
				})
				for {
					if contents, _ := os.ReadFile(path); string(contents) == "captured" {
						break
					}
					select {
					case <-timer.C:
					case <-ctx.Done():
						t.Fatal("browser shell did not write its rewind fixture file")
					}
				}
				if test.action == "Keep edits" {
					browser.steps(func(steps *browserSteps) {
						steps.waitHidden(`[aria-label="Live edits"]`)
					})
					if err := os.WriteFile(release, nil, 0600); err != nil {
						t.Fatal(err)
					}
				}
				turn, item := browserCompletedShell(ctx, t, native, manualThread, test.path)
				retainedIndex = seedBrowserSavedDiff(t, codexHome, manualThread, manualWorkspace,
					test.path, "captured", turn, item, retainedIndex)
				browser.steps(func(steps *browserSteps) {
					if test.action == "Keep edits" {
						steps.clickRole("button", "Changes")
						steps.waitFor(`(() => {
						const panel = [...document.querySelectorAll('aside')].find(pane => pane.textContent.includes('Saved Diff'));
						const file = [...(panel?.querySelectorAll('[data-file]') ?? [])].find(
							entry => entry.querySelector('summary')?.textContent.includes('keep.txt'));
						return !document.querySelector('[aria-label="Live edits"]') &&
							file?.textContent.includes('mchanges apply') &&
							file.querySelector('[data-diff-row=add]')?.textContent.includes('captured');
					})()`)
						steps.clickRole("button", "Changes")
					}
					steps.waitFor(idle)
					steps.fill("#composer-text", "/rewind")
					steps.press("Enter")
					waitForChoice := func(label string) {
						steps.waitFor(fmt.Sprintf(
							`[...document.querySelectorAll('[data-slot=dialog-content] button:enabled')].some(b => b.textContent.trim() === %q)`,
							label))
					}
					waitForChoice(test.message)
					steps.clickRole("button", test.message)
					// The captured-edit preview adds Revert edits and moves Keep edits.
					// Wait for both choices before targeting either button.
					waitForChoice("Revert edits")
					steps.clickRole("button", test.action)
					steps.waitFor(fmt.Sprintf(`!document.querySelector('[data-slot=dialog-content]') && ![...document.querySelectorAll('[data-kind=user]')].some(row => row.textContent.includes(%q))`, test.message))
				})
				if test.action == "Keep edits" {
					if contents, err := os.ReadFile(path); err != nil || string(contents) != "captured" {
						t.Fatalf("Keep edits changed the workspace file: %q, %v", contents, err)
					}
				} else if _, err := os.Stat(path); !os.IsNotExist(err) {
					t.Fatalf("Revert edits did not remove the captured file: %v", err)
				}
			}
			browser.steps(func(steps *browserSteps) {
				steps.waitText("Reference me.")
				steps.action("page.getByRole(%q, { name: %q }).click()", "button", "Display settings")
				steps.waitFor(`document.querySelector('[aria-label="Predictions"][aria-checked="true"]') !== null`)
				steps.press("Escape")
				steps.waitText(provider.prediction)
				steps.action("page.locator(%q).focus()", "#composer-text")
				steps.press("Tab")
				steps.waitFor(fmt.Sprintf(`document.activeElement?.id === 'composer-text' &&
				document.activeElement.textContent === %q && !document.querySelector('button[aria-label="Interrupt turn"]')`, provider.prediction))
				steps.fill("#composer-text", "")
				steps.action("page.getByRole(%q, { name: %q }).click()", "button", "Display settings")
				steps.click(`[aria-label="Predictions"][aria-checked="true"]`)
				steps.click(`[aria-label="Predictions"][aria-checked="false"]`)
				steps.press("Escape")
				steps.waitText(provider.prediction)
				steps.clickRole("button", provider.prediction)
				steps.waitFor(fmt.Sprintf(`document.activeElement?.id === 'composer-text' &&
				document.activeElement.textContent === %q`, provider.prediction))
				steps.fill("#composer-text", "")
				steps.action("page.getByRole(%q, { name: %q }).click()", "button", "Display settings")
				steps.click(`[aria-label="Predictions"][aria-checked="true"]`)
				steps.press("Escape")
				steps.waitFor(`!document.getElementById('composer-prediction')`)
			})
		},
	})
}

func checkDraftImageToken(browser *browserSteps, selector, prefix, placeholder string) {
	browser.waitFor(fmt.Sprintf(`(() => {
		const field = document.querySelector(%q);
		const image = field?.querySelector('[data-draft-attachment]');
		return image?.textContent === %q && field.querySelectorAll('[data-draft-attachment]').length === 1 &&
			image.previousSibling.nodeType === Node.TEXT_NODE && image.previousSibling.data === %q &&
			image.classList.contains('text-marker-image') &&
			getComputedStyle(image).fontWeight === '600' && !image.isContentEditable &&
			field.textContent === %q;
	})()`, selector, placeholder, prefix, prefix+placeholder+" "))
}

func setBrowserViewport(t *testing.T, browser *browserSteps, width, height int) {
	t.Helper()
	browser.resize(width, height)
	browser.waitFor(fmt.Sprintf(`(() => {
		if (innerWidth !== %d || innerHeight !== %d) return false;
		const wide = %t;
		return Boolean(document.querySelector('nav[aria-label="Threads"]')) === wide &&
			Boolean(document.querySelector('button[aria-label="Show sidebar"]')) === !wide;
	})()`, width, height, width >= 900))
}

func checkComposerPresets(t *testing.T, browser *browserSteps) {
	t.Helper()
	// The closed Session Details popover remains mounted with role="dialog".
	button := func(name string) {
		browser.clickRole("button", name)
	}
	open := func() {
		browser.waitFor(`(() => {
			const b = document.querySelector('button[aria-label="Attach"]');
			if (!b || b.disabled) return false;
			const r = b.getBoundingClientRect();
			return r.width > 0 && r.height > 0 && r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight;
		})()`)
		button("Attach")
		browser.clickRole("menuitem", "Presets")
		browser.waitVisible(`[data-slot=dialog-content] li:first-child button:enabled`)
	}
	for _, width := range []int{1280, 768, 390} {
		setBrowserViewport(t, browser, width, 844)
		if width == 390 {
			browser.action("page.emulateMedia({ colorScheme: %q })", "dark")
			browser.waitFor(`matchMedia('(prefers-color-scheme: dark)').matches`)
		}
		open()
		browser.waitFor(`(() => {
			const dialog = document.querySelector('[data-slot=dialog-content]');
			const row = dialog.querySelector('li button');
			const box = dialog.getBoundingClientRect();
			return dialog.querySelectorAll('ul kbd').length === 10 &&
				box.left >= 0 && box.right <= innerWidth && dialog.scrollWidth <= dialog.clientWidth &&
				(innerWidth > 640 || row.getBoundingClientRect().height >= 44);
		})()`)
		browser.press("Escape")
		browser.waitFor(`!document.querySelector('[data-slot=dialog-content]')`)
	}

	// Chromium fills two paragraphs; the Markdown draft separates them with a blank line.
	browser.fill("#composer-text", "Review carefully.\nKeep this line.")
	open()
	browser.press("1")
	browser.waitFor(`document.querySelector('[data-slot=dialog-content] textarea')?.value === 'Review carefully.\n\nKeep this line.'`)
	browser.fillLabel("Label", "你好")
	browser.fillLabel("Prompt or slash command", "!echo not a preset")
	button("Save")
	browser.waitText("Presets support prompts and slash commands, not shell commands.")
	browser.waitFor(`(() => {
		const dialog = document.querySelector('[data-slot=dialog-content]');
		return dialog.querySelector('textarea')?.value === '!echo not a preset' &&
			dialog.querySelector('input[name=label]')?.value === '你好';
	})()`)
	browser.fillLabel("Prompt or slash command", "Review carefully.\n\nKeep this line.")
	button("Save")
	browser.waitText("你好")
	browser.press("Escape")
	browser.waitFor(`!document.querySelector('[data-slot=dialog-content]')`)
	browser.waitFor(`document.querySelector('#composer-text').innerText === 'Review carefully.\n\nKeep this line.'`)
	open()
	button("Edit preset 1")
	browser.fillLabel("Label", "你好 renamed")
	button("Save")
	browser.waitText("你好 renamed")
	button("Edit preset 1")
	browser.fillLabel("Prompt or slash command", "Review carefully.")
	button("Save")
	button("Replace preset 1")
	browser.waitText("你好 renamed")
	browser.press("1")
	browser.waitFor(`!document.querySelector('[data-slot=dialog-content]') && document.querySelector('#composer-text').innerText === 'Review carefully.'`)

	browser.fill("#composer-text", "日本語 $你好 afterwards")
	browser.evaluate(`getSelection().collapse(document.querySelector('#composer-text p').firstChild, 7)`)
	browser.waitText("你好 renamed")
	browser.press("Enter")
	browser.waitFor(`(() => {
		const f = document.querySelector('#composer-text');
		return f.textContent === '日本語 Review carefully. afterwards' && getSelection().anchorOffset === 21 &&
			!document.querySelector('[aria-label="Attachments"]');
	})()`)
	open()
	button("Delete preset 1")
	button("Delete preset 1")
	browser.waitFor(`!!document.querySelector('[data-slot=dialog-content] button[aria-label="Add preset 1"]:enabled')`)
	browser.press("Escape")
	browser.waitFor(`!document.querySelector('[data-slot=dialog-content]')`)
	browser.fill("#composer-text", "/")
	browser.waitFor(`(() => {
		const menu = document.querySelector('[aria-label="Slash commands"]');
		return menu?.textContent.includes('/compact') && !menu.textContent.includes('/presets');
	})()`)
	browser.fill("#composer-text", "")
	browser.action("page.emulateMedia({ colorScheme: %q })", "light")
	browser.waitFor(`!matchMedia('(prefers-color-scheme: dark)').matches`)
	setBrowserViewport(t, browser, 1280, 900)
}

// Use the completed native shell item to seed the retained rewind fixture.
func browserCompletedShell(ctx context.Context, t *testing.T, native *nativeAppServerWire, thread, filename string) (turn, item string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	for {
		select {
		case message, ok := <-native.Events():
			if !ok {
				t.Fatal("native connection closed while waiting for the shell")
			}
			if message.Method != "item/completed" {
				continue
			}
			var completed struct {
				ThreadID string `json:"threadId"`
				TurnID   string `json:"turnId"`
				Item     struct {
					ID      string `json:"id"`
					Type    string `json:"type"`
					Command string `json:"command"`
					Status  string `json:"status"`
				} `json:"item"`
			}
			if err := json.Unmarshal(message.Params, &completed); err != nil {
				t.Fatal(err)
			}
			if completed.ThreadID == thread && completed.Item.Type == "commandExecution" &&
				completed.Item.Status == "completed" && strings.Contains(completed.Item.Command, filename) {
				return completed.TurnID, completed.Item.ID
			}
		case <-ctx.Done():
			t.Fatalf("native notification did not complete the shell for %q: %v", filename, ctx.Err())
		}
	}
}

// Append a retained fixture record without relying on a runtime capture producer.
func seedBrowserSavedDiff(t *testing.T, codexHome, thread, workspace, name, contents, turn, item string, entries []map[string]any) []map[string]any {
	t.Helper()
	now := time.Now()
	dir := filepath.Join(codexHome, "change-history", thread)
	for _, sub := range []string{"blobs", "records"} {
		if err := os.MkdirAll(filepath.Join(dir, sub), 0700); err != nil {
			t.Fatal(err)
		}
	}
	writeJSON := func(path string, value any) {
		t.Helper()
		data, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		writeHostFixture(t, filepath.Join(dir, path), string(data), 0600)
	}
	sequence := len(entries) + 1
	id := fmt.Sprintf("shell%d", sequence)
	hash := fmt.Sprintf("%x", sha256.Sum256([]byte(contents)))
	writeHostFixture(t, filepath.Join(dir, "blobs", hash), contents, 0600)
	author := map[string]any{"kind": "unattributed"}
	writeJSON("records/"+id+".json", map[string]any{
		"schema_version": 1, "id": id, "sequence": sequence, "recorded_at_ms": now.UnixMilli(),
		"metadata": map[string]any{
			"thread_id": thread, "session_id": thread, "turn_id": turn, "call_id": item,
			"author": author, "source_kind": "mchanges_apply", "workspace_root": workspace,
			"created_at": now.Unix(),
		},
		"files": []map[string]any{{
			"rel_path": name, "abs_path": filepath.Join(workspace, name),
			"kind": map[string]any{"kind": "add"}, "before": map[string]any{"state": "missing"},
			"after":    map[string]any{"state": "present", "blob_hash": hash, "byte_len": len(contents), "is_binary": false},
			"coverage": map[string]any{"status": "complete"}, "scope": "workspace",
		}},
	})
	entries = append(entries, map[string]any{
		"id": id, "sequence": sequence, "thread_id": thread, "call_id": item,
		"author": author, "source_kind": "mchanges_apply", "created_at": now.Unix(),
		"file_paths": []string{name}, "has_incomplete_coverage": false,
	})
	writeJSON("fixture-index.json", map[string]any{
		"schema_version": 1, "next_sequence": sequence + 1, "thread_streams": map[string]string{},
		"stream_next": map[string]int{"shell": sequence + 1},
		"entries": entries,
	})
	if err := os.Rename(filepath.Join(dir, "fixture-index.json"), filepath.Join(dir, "index.json")); err != nil {
		t.Fatal(err)
	}
	return entries
}
