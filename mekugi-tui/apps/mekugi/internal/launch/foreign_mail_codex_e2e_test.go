//go:build codex_e2e

package launch

import (
	"bytes"

	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
)

const foreignBody = "Review @note.txt together."

type foreignMailProvider struct {
	mu               sync.Mutex
	main, side       string
	waiting, release chan struct{}
}

func (p *foreignMailProvider) respond(ctx context.Context, body []byte, headers http.Header) (*http.Response, error) {
	p.mu.Lock()
	metadata, _ := fixtureTurnMetadata(headers)
	if p.main == "" {
		p.main = metadata.ThreadID
		p.mu.Unlock()
		return nativeCollabResponse("", "Main ready.")
	}
	if metadata.ThreadID == p.main {
		wait := p.waiting
		p.waiting = nil
		p.mu.Unlock()
		if wait != nil {
			close(wait)
			select {
			case <-p.release:
			case <-ctx.Done():
				return nil, ctx.Err()
			}
			return nativeCollabResponse("text('Checkpoint');", "")
		}
		if !bytes.Contains(body, []byte("private fixture contents")) {
			return nativeCollabResponse("", "Source missing.")
		}
		return nativeCollabResponse("", "Main received.")
	}
	if p.side == "" {
		p.side = metadata.ThreadID
		p.mu.Unlock()
		return nativeCollabResponse("text(await tools.collaboration__send_message({target:"+strconv.Quote(p.main)+", message:"+strconv.Quote(foreignBody)+"}));", "")
	}
	p.mu.Unlock()
	return nativeCollabResponse("", "Side finished.")
}

func TestForeignMailTranscriptsCodexE2E(t *testing.T) {
	t.Setenv("XDG_STATE_HOME", t.TempDir())
	workspace := t.TempDir()
	if err := os.WriteFile(filepath.Join(workspace, "note.txt"), []byte("private fixture contents"), 0600); err != nil {
		t.Fatal(err)
	}
	waiting := make(chan struct{})
	provider := &foreignMailProvider{waiting: waiting, release: make(chan struct{})}
	server := httptest.NewServer(fixtureResponsesHandler(provider))
	defer server.Close()
	environment := routerFaultCodexEnvironment(t)
	binary, err := exec.LookPath("mekugi-app-server")
	if err != nil {
		t.Fatal(err)
	}
	command := func(ctx context.Context) *exec.Cmd {
		cmd := exec.CommandContext(ctx, binary, "-c", `model_providers.preview={name="preview",base_url=`+strconv.Quote(server.URL+"/v1")+`,wire_api="responses",requires_openai_auth=false}`, "-c", `model_provider="preview"`, "-c", `model="gpt-6-astra"`, "-c", "features.plugins=false", "-c", "features.multi_agent_v2.enabled=true", "-c", "features.multi_agent_v2.disable_native_tools=false")
		cmd.Env, cmd.Dir = environment, workspace
		return cmd
	}
	terminal := startAppResumeTerminal(t, command, "")
	terminal.awaitReady()
	terminal.send("Start Main\r")
	terminal.await("Main ready.")
	terminal.await("completed")
	terminal.send("Hold Main\r")
	select {
	case <-waiting:
	case <-terminal.ctx.Done():
		t.Fatal(terminal.ctx.Err())
	}
	terminal.send("/oneoff Send Main the review request\r")
	terminal.await("Side finished.")
	terminal.await("completed")
	checkMail := func(terminal *appResumeTerminal, view, prompt, route string) {
		t.Helper()
		terminal.awaitMatch(view, func(frame string) bool {
			return strings.Contains(frame, prompt) && strings.Contains(frame, "✉ "+route) && strings.Count(frame, foreignBody) == 1 && !strings.Contains(frame, "private fixture contents")
		})
		for row := range strings.SplitSeq(terminal.screen.String(), "\n") {
			if strings.Contains(row, "✉") {
				t.Log(view + ": " + strings.TrimSpace(row))
			}
		}
	}
	checkMail(terminal, "live outbox", "Send Main the review request", "/oneoff → main")
	terminal.send("\x1b[<0;4;30M\x1b[<0;4;30m")
	close(provider.release)
	terminal.await("Main received.")
	terminal.await("completed")
	checkMail(terminal, "live inbox", "Hold Main", "/oneoff → main")
	terminal.quit()
	provider.mu.Lock()
	main, side := provider.main, provider.side
	provider.mu.Unlock()
	for _, saved := range []struct{ thread, view, prompt, route string }{
		{main, "resumed inbox", "Hold Main", side + " → main"},
		{side, "resumed outbox", "Send Main the review request", "main → " + main},
	} {
		reopened := startAppResumeTerminal(t, command, saved.thread)
		reopened.awaitReady()
		checkMail(reopened, saved.view, saved.prompt, saved.route)
		reopened.quit()
	}
}
