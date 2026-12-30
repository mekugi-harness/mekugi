//go:build codex_e2e

package launch

import (
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"testing"
)

func TestNestedNativeToolsExecuteWithoutChangeCapture(t *testing.T) {
	workspace, codexHome := t.TempDir(), shortTempDir(t)
	gatePath := filepath.Join(shortTempDir(t), "nested-release.flag")
	bash := hostFixtureShellExecutable(t, "bash")
	const shellWrite = "printf '%s' \"$MEKUGI_CHANGE_HISTORY_DIR\" >nested-store.txt && printf 'command-result\\n' >nested-command.txt"
	const partialWrite = "printf 'partial-result\\n' >nested-partial.txt; exit 7"
	yieldedWrite := fmt.Sprintf("printf 'yielded-result\\n' >nested-yielded.txt; while [ ! -f %s ]; do sleep 0.05; done", quoteShellWord(gatePath))
	releaseCmd := fmt.Sprintf("touch %s", quoteShellWord(gatePath))
	var threadID string
	provider := &toolFrontendCodexProvider{
		program: fmt.Sprintf(`// @exec: {"yield_time_ms": 30000}
const shell = %s;
const written = await tools.exec_command({cmd:%s,shell,login:false});
if (written.exit_code !== 0) throw new Error(JSON.stringify(written));
const partial = await tools.exec_command({cmd:%s,shell,login:false});
if (partial.exit_code !== 7) throw new Error(JSON.stringify(partial));
const started = await tools.exec_command({cmd:%s,shell,login:false,background:true});
if (typeof started.session_id !== "number") throw new Error(JSON.stringify(started));
const list = {cmd:"mchanges --mine --list",shell,login:false};
const pending = await tools.exec_command(list);
if (pending.exit_code !== 0 || pending.output.includes("nested-yielded.txt")) throw new Error(JSON.stringify(pending));
const released = await tools.exec_command({cmd:%s,shell,login:false});
if (released.exit_code !== 0) throw new Error(JSON.stringify(released));
const waited = await tools.wait_command({session_ids:[started.session_id],wait_mode:"all"});
if (waited.results.length !== 1 || waited.results[0].exit_code !== 0) throw new Error(JSON.stringify(waited));
const seen = await tools.exec_command(list);
if (seen.exit_code !== 0 || seen.output.trim() !== "No captured changes.") throw new Error(JSON.stringify(seen));
text(seen.output);
text("HOST_RESULT_VERIFIED");`, e2eMustMarshalJSON(bash), e2eMustMarshalJSON(shellWrite), e2eMustMarshalJSON(partialWrite), e2eMustMarshalJSON(yieldedWrite), e2eMustMarshalJSON(releaseCmd)),
		expected:  []string{"No captured changes.", "HOST_RESULT_VERIFIED"},
		finalText: "Nested commands completed.",
		observeRequest: func(_ []byte, headers http.Header) error {
			metadata, _ := fixtureTurnMetadata(headers)
			if metadata.ThreadID == "" {
				return errors.New("model request omitted its thread ID")
			}
			if threadID != "" && threadID != metadata.ThreadID {
				return errors.New("model request changed thread after nested tools")
			}
			threadID = metadata.ThreadID
			return nil
		},
	}
	if !t.Run("managed runtime", func(t *testing.T) {
		runAppServerPreviewWith(t, provider, nil, appServerPreview{
			managedRuntime: true, workspace: workspace,
			environment:   []string{"SHELL=" + bash, "CODEX_HOME=" + codexHome, "TMPDIR=" + shortTempDir(t)},
			codexArgs:     []string{"-c", `sandbox_mode="danger-full-access"`},
			completedText: provider.finalText,
		})
	}) {
		return
	}
	assertHostFile(t, filepath.Join(workspace, "nested-command.txt"), "command-result\n")
	assertHostFile(t, filepath.Join(workspace, "nested-partial.txt"), "partial-result\n")
	assertHostFile(t, filepath.Join(workspace, "nested-yielded.txt"), "yielded-result\n")
	store := filepath.Join(codexHome, "change-history", threadID)
	assertHostFile(t, filepath.Join(workspace, "nested-store.txt"), store)
	if _, err := os.Lstat(store); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("expected no capture store at %s, got %v", store, err)
	}
}
