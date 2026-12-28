//go:build codex_e2e

package launch

import (
	"bytes"
	"context"
	"encoding/base64"

	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"

	json "encoding/json/v2"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
)

// questionCodexProvider makes the installed Codex emit the real tool call and
// records each subsequent provider request. No live model or account is used.
type questionCodexProvider struct {
	mu       sync.Mutex
	mode     string
	requests chan []byte
	first    chan struct{}
	gate     chan struct{}
	turns    int
}

func (p *questionCodexProvider) respond(ctx context.Context, body []byte, _ http.Header) (*http.Response, error) {
	p.mu.Lock()
	p.turns++
	turn := p.turns
	p.mu.Unlock()
	select {
	case p.requests <- bytes.Clone(body):
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	var gate chan struct{}
	switch {
	case turn == 1:
		gate = p.first
	case p.mode == "async" && turn == 2:
		gate = p.gate
	}
	if gate != nil {
		select {
		case <-gate:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	if turn > 1 {
		return fixtureResponsesSuccess(), nil
	}
	if p.mode == "async" {
		args := map[string]any{"questions": []any{map[string]any{
			"question": "Who should receive the update?", "options": []any{map[string]any{"label": "Customers"}, map[string]any{"label": "Internal team"}},
		}}}
		return mchangesNestedCodexResponse(turn, map[string]any{
			"type": "custom_tool_call", "id": "question-item-async", "call_id": "question-call-async",
			"name": "exec", "namespace": "functions", "status": "completed",
			"input": fmt.Sprintf("text(await tools.request_user_input_async(%s))", e2eMustMarshalJSON(args)),
		}), nil
	}
	name, args := "request_user_input", map[string]any{"questions": []any{map[string]any{
		"header": "Scope", "question": "Which release scope?",
		"options": []any{map[string]any{"label": "Narrow", "description": "Only the affected path"}, map[string]any{"label": "Broad", "description": "Every path"}},
	}}}
	item := map[string]any{"type": "function_call", "id": fmt.Sprintf("question-item-%s", p.mode), "call_id": fmt.Sprintf("question-call-%s", p.mode), "name": name, "arguments": string(e2eMustMarshalJSON(args)), "status": "completed"}

	response := map[string]any{"id": "question-response", "status": "completed", "output": []any{item}, "usage": map[string]any{"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}}
	return fixtureResponsesStream(fixtureResponsesSSE(
		map[string]any{"type": "response.created", "response": map[string]any{"id": "question-response", "status": "in_progress", "output": []any{}}},
		map[string]any{"type": "response.output_item.added", "output_index": 0, "item": item},
		map[string]any{"type": "response.function_call_arguments.done", "item_id": item["id"], "arguments": item["arguments"]},
		map[string]any{"type": "response.output_item.done", "output_index": 0, "item": item},
		map[string]any{"type": "response.completed", "response": response},
	)), nil
}

func TestUserInputQuestionsNativeCodexE2E(t *testing.T) {
	for _, tc := range []struct {
		mode       string
		image      bool
		bareArrows bool
	}{{"async", false, false}, {"sync", false, false}, {"async", true, false}, {"sync", true, false}, {"async", false, true}, {"sync", false, true}} {
		name := tc.mode
		if tc.image {
			name += "-image"
		}
		if tc.bareArrows {
			name += "-arrows"
		}
		t.Run(name, func(t *testing.T) {
			mode := tc.mode
			imagePath := ""
			if tc.image {
				imagePath = answerImageFixture(t)
			}
			answer := func(terminal *appResumeTerminal) {
				t.Helper()
				if tc.bareArrows {
					terminal.send("one two\x1b[D\x1b[DX\x1b[CY")
					terminal.await("one tXwYo")
					terminal.send("\r")
					return
				}
				if !tc.image {
					terminal.send("1\r")
					return
				}
				terminal.send("\x1b[200~" + imagePath + "\x1b[201~")
				terminal.await("[Image 1]")
				terminal.send("\r")
			}
			binary := "codex"
			var command []string
			if mode == "async" {
				binary = "mekugi-app-server"
			} else {
				command = []string{"app-server"}
			}
			codex, err := exec.LookPath(binary)
			if err != nil {
				t.Fatalf("installed %s is required: %v", binary, err)
			}
			provider := &questionCodexProvider{mode: mode, requests: make(chan []byte, 8), gate: make(chan struct{})}
			gateClosed := false
			server := httptest.NewServer(fixtureResponsesHandler(provider))
			defer server.Close()
			defer func() {
				if !gateClosed {
					close(provider.gate)
				}
			}()

			environment, workspace := routerFaultCodexEnvironment(t), t.TempDir()
			terminal := startAppResumeTerminal(t, func(ctx context.Context) *exec.Cmd {
				args := append(command, "-c", `model_providers.questions={name="questions",base_url=`+strconv.Quote(server.URL+"/v1")+`,wire_api="responses",requires_openai_auth=false}`,
					"-c", `model_provider="questions"`, "-c", `model="gpt-6-astra"`, "-c", "features.plugins=false", "-c", "features.default_mode_request_user_input=true")
				cmd := exec.CommandContext(ctx, codex, args...)
				cmd.Env, cmd.Dir = environment, workspace
				return cmd
			}, "")
			next := func() []byte {
				t.Helper()
				select {
				case request := <-provider.requests:
					return request
				case <-terminal.ctx.Done():
					t.Fatalf("no provider request: %v\n%s", terminal.ctx.Err(), terminal.screen.String())
					return nil
				}
			}
			terminal.awaitReady()
			terminal.send("Ask the release question\r")
			_ = next()
			if mode == "async" {
				terminal.await("Who should receive the update?")
				_ = next() // The async tool returns immediately; keep the turn running.
				terminal.send("\x02q")
				terminal.await("1 of 1")
				answer(terminal)
				terminal.awaitMatch("inline answer while the original turn is held open", func(screen string) bool {
					return strings.Contains(screen, "1 question · answered") && !strings.Contains(screen, "<question_answers>")
				})
				close(provider.gate)
				gateClosed = true
				request := next()
				var parsed struct {
					Input []struct {
						Role    string `json:"role"`
						Content []struct {
							Text string `json:"text"`
						} `json:"content"`
					} `json:"input"`
				}
				if err := json.Unmarshal(request, &parsed); err != nil {
					t.Fatal(err)
				}
				var replies []binding.QuestionAnswer
				for _, item := range parsed.Input {
					if item.Role != "user" {
						continue
					}
					for _, part := range item.Content {
						replies = append(replies, binding.QuestionReplies(part.Text)...)
					}
				}
				want := binding.QuestionAnswer{ID: "q1", Choice: 1}
				switch {
				case tc.image:
					want.Choice, want.Other = 0, "[Image 1]"
				case tc.bareArrows:
					want.Choice, want.Other = 0, "one tXwYo"
				}
				if !slices.Equal(replies, []binding.QuestionAnswer{want}) {
					t.Fatalf("mid-turn provider got compact answers %+v, want exactly %+v", replies, want)
				}
				if tc.image {
					assertQuestionProviderImage(t, request, imagePath)
				}
			} else {
				terminal.await("Which release scope?")
				terminal.send("\x02q") // The just-submitted composer is not idle yet.
				terminal.await("1 of 1")
				answer(terminal)
				request := next()
				var observed struct {
					Input []struct {
						Type   string `json:"type"`
						CallID string `json:"call_id"`
						Output string `json:"output"`
					} `json:"input"`
				}
				if err := json.Unmarshal(request, &observed); err != nil {
					t.Fatal(err)
				}
				found := false
				for _, item := range observed.Input {
					if item.Type != "function_call_output" || item.CallID != "question-call-sync" {
						continue
					}
					var result []binding.QuestionAnswer
					if err := json.Unmarshal([]byte(item.Output), &result); err != nil {
						t.Fatal(err)
					}
					answers := result
					want := ""
					if tc.bareArrows {
						want = "one tXwYo"
					}
					if tc.image {
						want = "[Image 1] "
					}
					found = len(answers) == 1 && answers[0].ID == "q1" && (want == "" && answers[0].Choice == 1 || want != "" && answers[0].Other == want)
					if !found {
						t.Fatalf("sync answer = %+v; want %q", answers, want)
					}
				}
				if !found {
					t.Fatal("sync answer was not delivered as the matching tool result")
				}
				if tc.image {
					if !bytes.Contains(request, []byte(`"type":"input_image"`)) {
						request = next()
					}
					assertQuestionProviderImage(t, request, imagePath)
				}
				terminal.awaitMatch("sync question resolved", func(screen string) bool {
					return !strings.Contains(screen, "turn waiting") && strings.Contains(screen, "Completed")
				})
			}
			terminal.await("completed")
			terminal.quit()
		})
	}
}

func assertQuestionProviderImage(t *testing.T, request []byte, path string) {
	t.Helper()
	image, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	wantURL := "data:image/png;base64," + base64.StdEncoding.EncodeToString(image)
	var body struct {
		Input []struct {
			Role    string `json:"role"`
			Content []struct {
				Type string `json:"type"`
				Text string `json:"text"`
				URL  string `json:"image_url"`
			} `json:"content"`
		} `json:"input"`
	}
	if err := json.Unmarshal(request, &body); err != nil {
		t.Fatal(err)
	}
	images, framed := 0, false
	for _, item := range body.Input {
		if item.Role != "user" {
			continue
		}
		for i, part := range item.Content {
			if part.Type != "input_image" {
				continue
			}
			images++
			if part.URL != wantURL {
				t.Fatal("answer image bytes changed or missing")
			}
			if i > 0 && i+1 < len(item.Content) {
				// The server owns a copied image path, while its bytes and the
				// host's surrounding frame must survive answer submission.
				framed = strings.HasPrefix(item.Content[i-1].Text, "<image") && item.Content[i+1].Text == "</image>"
			}
		}
	}
	if images != 1 || !framed {
		t.Fatalf("answer did not reuse the host image frame: images=%d framed=%v", images, framed)
	}
}
