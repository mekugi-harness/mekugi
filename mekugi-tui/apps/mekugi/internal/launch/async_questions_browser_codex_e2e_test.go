//go:build codex_e2e

package launch

import (
	"encoding/base64"
	json "encoding/json/v2"
	"fmt"
	"io"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/charmbracelet/x/vt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/connector"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
)

// The rendered browser sends an answer through the real connector and native
// app-server while a scripted provider holds the active turn open.
func TestAsyncQuestionOptionThroughNativeBrowser(t *testing.T) {
	requireNativeBrowser(t)
	t.Run("default", func(t *testing.T) { testAsyncQuestionOptionThroughNativeBrowser(t, false) })
	t.Run("away", func(t *testing.T) { testAsyncQuestionOptionThroughNativeBrowser(t, true) })
}

func testAsyncQuestionOptionThroughNativeBrowser(t *testing.T, away bool) {
	t.Helper()
	browser := openNativeBrowser(t)
	ctx := browser.ctx
	const token = "abababababababababababababababababababababababababababababababab"
	tokenFile := filepath.Join(shortTempDir(t), "token")
	if err := os.WriteFile(tokenFile, []byte(token+"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	imagePath := answerImageFixture(t)
	imageBytes, err := os.ReadFile(imagePath)
	if err != nil {
		t.Fatal(err)
	}
	imageBase64 := base64.StdEncoding.EncodeToString(imageBytes)
	const assertInlineAnswer = `async page => {
		const question = page.locator('[data-kind="question"]');
		await question.getByText("After QA.", { exact: true }).waitFor();
		await question.getByRole("img", { name: "Answer image 1" })
			.evaluate((image) => image.decode());
		await page.locator("[data-prompt]").waitFor({ state: "hidden" });
		if ((await page.locator('[data-kind="user"]').allTextContents()).some(
			(text) => text.includes("question_answers") || text.includes("After QA.")
		)) throw new Error("Answer was rendered as a user message.");
	}`
	const awayStatus = `page.getByRole("status").filter({ hasText: /^Away$/ })`
	socket := make(chan string, 1)
	integration := appServerIntegration{controlSocket: socket}
	provider := &questionCodexProvider{mode: "async", requests: make(chan []byte, 8), gate: make(chan struct{})}
	if away {
		provider.first = make(chan struct{})
	}
	openGate := func() {
		select {
		case <-provider.gate:
		default:
			close(provider.gate)
		}
	}
	defer openGate()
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
	runAppServerPreviewWith(t, provider, nil, appServerPreview{
		managedRuntime: true, integration: &integration, completedText: "completed", saveBeforePrompt: true,
		environment: []string{"SHELL=/bin/bash", "CODEX_HOME=" + t.TempDir()},
		beforePrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			bridge, err := connector.New(connector.Options{
				SocketPath: <-socket, TokenFile: tokenFile, Origins: []string{browser.url},
			})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = bridge.Close() })
			remote := httptest.NewServer(bridge)
			t.Cleanup(remote.Close)
			browser.runCode(fmt.Sprintf(`async page => {
				await page.getByLabel("Machine name").fill("Native question fixture");
				await page.getByLabel("Connector URL").fill(%q);
				await page.getByLabel("Access token").fill(%q);
				await page.getByRole("button", { name: "Connect", exact: true }).click();
				await page.getByRole("navigation", { name: "Threads" }).getByRole("link").first().click();
				await page.getByText(%q, { exact: true }).waitFor();
			}`, remote.URL, token, browserWarmupReply))
		},
		duringTurn: func(t *testing.T, outer io.Writer, await func(string), awaitFrame func(func(string) bool), _ *vt.Emulator) {
			next()
			if away {
				released := false
				defer func() {
					if !released {
						close(provider.first)
					}
					openGate()
				}()
				if _, err := io.WriteString(outer, "/away\r"); err != nil {
					t.Fatal(err)
				}
				await("Away ·")
				browser.runCode(`async page => ` + awayStatus + `.waitFor()`)
				browser.run("reload")
				browser.runCode(`async page => ` + awayStatus + `.waitFor()`)
				close(provider.first)
				released = true
				browser.runCode(`async page => page.locator("[data-prompt]").waitFor()`)
				select {
				case <-provider.requests:
					t.Fatal("native provider received another request while away")
				default:
				}
			} else {
				next()
			}
			browser.runCode(fmt.Sprintf(`async page => {
				const prompt = page.locator("[data-prompt]");
				await prompt.getByRole("radio", { name: "Customers", exact: true }).check();
				const note = prompt.getByRole("textbox", { name: "Note (optional)" });
				await note.fill("After QA.");
				await note.evaluate((element, png) => {
					const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
					const data = new DataTransfer();
					data.items.add(new File([bytes], "answer.png", { type: "image/png" }));
					element.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data }));
				}, %q);
				await prompt.getByRole("list", { name: "Attachments" }).waitFor();
				await prompt.getByRole("button", { name: "Submit answer" }).click();
				if (%t) await prompt.getByRole("status").filter({ hasText: "Submitted." }).waitFor();
			}`, imageBase64, !away))
			if away {
				browser.runCode(`async page => ` + awayStatus + `.waitFor({ state: "hidden" })`)
				awaitFrame(func(frame string) bool { return !strings.Contains(frame, "Away ·") })
			}
			openGate()
			var request struct {
				Input []struct {
					Role    string `json:"role"`
					Content []struct {
						Text     string `json:"text"`
						ImageURL string `json:"image_url"`
					} `json:"content"`
				} `json:"input"`
			}
			body := next()
			if err := json.Unmarshal(body, &request); err != nil {
				t.Fatal(err)
			}
			var replies []binding.QuestionAnswer
			var replyImages []string
			for _, item := range request.Input {
				if item.Role != "user" {
					continue
				}
				previousCount := len(replies)
				for _, part := range item.Content {
					replies = append(replies, binding.QuestionReplies(part.Text)...)
				}
				if len(replies) != previousCount {
					for _, part := range item.Content {
						if part.ImageURL != "" {
							replyImages = append(replyImages, part.ImageURL)
						}
					}
				}
			}
			want := []binding.QuestionAnswer{{ID: "q1", Choice: 1, Note: "After QA."}}
			if !slices.Equal(replies, want) {
				t.Fatalf("native provider received %+v, want %+v", replies, want)
			}
			if !slices.Equal(replyImages, []string{"data:image/png;base64," + imageBase64}) {
				t.Fatal("native provider did not receive the image on the answer input")
			}
			browser.runCode(assertInlineAnswer)
		},
		afterPrompt: func(t *testing.T, _ io.Writer, _ func(string), _ func(func(string) bool), _ *vt.Emulator) {
			browser.run("reload")
			browser.runCode(assertInlineAnswer)
		},
	})
}
