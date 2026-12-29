//go:build codex_e2e

package launch

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"os/exec"
	"strconv"
	"strings"
	"testing"
)

type answerStages struct {
	release [3]chan struct{}
}

// Use one held-open response. No later text can reach either renderer
// until both clients have observed the current, still incomplete, prefix.
func (p *answerStages) respond(ctx context.Context, _ []byte, _ http.Header) (*http.Response, error) {
	reader, writer := io.Pipe()
	stop := context.AfterFunc(ctx, func() { _ = writer.CloseWithError(ctx.Err()) })
	go func() {
		defer stop()
		defer writer.Close()
		const id = "calculator"
		parts := []string{
			"```mekugi-ui\n<Stack><Heading>Circle calcula",
			"tor</Heading></Stack>\nconst [r,setR]=useState(5);\n" +
				`<Slider label="Radius" min={1} max={10} step={1} value={r} onChange={setR}/>`,
			"\nconst square=r*r;\n" +
				`<Text>Square: {square}</Text><Metric label="Area" value={12`,
			"3}/>\n```\nFinished.",
		}
		emit := func(events ...any) bool {
			_, err := io.WriteString(writer, fixtureResponsesSSE(events...))
			return err == nil
		}
		if !emit(
			map[string]any{"type": "response.created", "response": map[string]any{"id": id, "status": "in_progress", "output": []any{}}},
			map[string]any{"type": "response.output_item.added", "output_index": 0, "item": map[string]any{
				"type": "message", "id": id, "role": "assistant", "status": "in_progress", "content": []any{},
			}},
			map[string]any{"type": "response.content_part.added", "item_id": id, "output_index": 0, "content_index": 0, "part": map[string]any{"type": "output_text", "text": ""}},
		) {
			return
		}
		for i, piece := range parts {
			if !emit(map[string]any{"type": "response.output_text.delta", "item_id": id, "output_index": 0, "content_index": 0, "delta": piece}) {
				return
			}
			if i < len(p.release) {
				select {
				case <-p.release[i]:
				case <-ctx.Done():
					return
				}
			}
		}
		item := map[string]any{
			"type": "message", "id": id, "role": "assistant", "status": "completed",
			"content": []any{map[string]any{"type": "output_text", "text": strings.Join(parts, ""), "annotations": []any{}}},
		}
		emit(
			map[string]any{"type": "response.output_item.done", "output_index": 0, "item": item},
			map[string]any{"type": "response.completed", "response": map[string]any{"id": id, "status": "completed", "output": []any{item}, "usage": map[string]any{"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}}},
		)
	}()
	return &http.Response{StatusCode: http.StatusOK, Header: http.Header{"Content-Type": {"text/event-stream"}}, Body: reader}, nil
}

func TestProgressiveAnswerThroughNativeBrowser(t *testing.T) {
	requireNativeBrowser(t)
	stages := &answerStages{}
	for i := range stages.release {
		stages.release[i] = make(chan struct{})
	}
	server := httptest.NewServer(fixtureResponsesHandler(stages))
	defer server.Close()
	environment, workspace := routerFaultCodexEnvironment(t), t.TempDir()
	term := startAppResumeTerminal(t, func(ctx context.Context) *exec.Cmd {
		cmd := exec.CommandContext(ctx, "mekugi-app-server",
			"-c", `model_providers.preview={name="preview",base_url=`+strconv.Quote(server.URL+"/v1")+`,wire_api="responses",requires_openai_auth=false}`,
			"-c", `model_provider="preview"`, "-c", `model="gpt-6-astra"`, "-c", "features.plugins=false")
		cmd.Env, cmd.Dir = environment, workspace
		return cmd
	}, "")
	defer term.cancel()
	term.awaitReady()
	term.send("Show a live calculator\r")
	term.await("Circle calcula")
	browser := openNativeBrowser(t)
	connectNativeBrowser(t, browser, term.socket)
	browser.runCode(`async page => {
		await page.getByRole("heading", {name: "Circle calcula", exact: true}).waitFor();
	}`)
	close(stages.release[0])
	term.await("Radius")
	term.send("\x1bi\x1b[C")
	term.await("› Radius")
	browser.runCode(`async page => {
		const slider = page.getByRole("slider", {name: "Radius"});
		await slider.press("ArrowRight");
		await slider.evaluate(el => el.dataset.edited = "true");
	}`)
	close(stages.release[1])
	term.await("Square: 36")
	browser.runCode(`async page => {
		await page.getByText("Square: 36", {exact: true}).waitFor();
		await page.locator("[data-intelligent-ui]").getByRole("progressbar").waitFor();
		if (await page.getByText("12", {exact: true}).count()) throw Error("partial number");
	}`)
	close(stages.release[2])
	term.await("Finished.")
	if !strings.Contains(term.screen.String(), "Square: 36") {
		t.Fatalf("terminal lost interactive state on completion:\n%s", term.screen.String())
	}
	browser.runCode(`async page => {
		await page.getByText("Finished.", {exact: true}).waitFor();
		await page.getByText("123", {exact: true}).waitFor();
		const slider = page.getByRole("slider", {name: "Radius"});
		if (await slider.inputValue() !== "6" ||
			!(await slider.evaluate(el => el.dataset.edited && el === document.activeElement)))
			throw Error("slider value, identity or focus lost across seal");
	}`)
}
