//go:build codex_e2e

package launch

import (
	"errors"
	"fmt"
	"net/http"
	"path/filepath"
	"testing"
)

func TestNestedNativeToolsExecuteWithoutChangeCapture(t *testing.T) {
	workspace, sessionRoot := t.TempDir(), shortTempDir(t)
	bash := hostFixtureShellExecutable(t, "bash")
	const patch = "*** Begin Patch\n*** Add File: nested-patch.txt\n+patch-result\n*** End Patch\n"
	const rejected = "*** Begin Patch\n*** Update File: nested-patch.txt\n@@\n-absent-before-line\n+replacement\n*** End Patch\n"
	const shellWrite = "printf 'command-result\\n' >nested-command.txt"
	const partialWrite = "printf 'partial-result\\n' >nested-partial.txt; exit 7"
	const yieldedWrite = "printf 'yielded-result\\n' >nested-yielded.txt; IFS= read -r continue"
	var threadID string
	provider := &toolFrontendCodexProvider{
		program: fmt.Sprintf(`// @exec: {"yield_time_ms": 30000}
await tools.apply_patch(%s);
const shell = %s;
const written = await tools.exec_command({cmd:%s,shell,login:false});
if (written.exit_code !== 0) throw new Error(JSON.stringify(written));
let rejected = false;
try { await tools.apply_patch(%s); } catch (_) { rejected = true; }
if (!rejected) throw new Error("invalid patch did not fail");
const partial = await tools.exec_command({cmd:%s,shell,login:false});
if (partial.exit_code !== 7) throw new Error(JSON.stringify(partial));
const started = await tools.exec_command({cmd:%s,shell,login:false,tty:true,yield_time_ms:250});
if (typeof started.session_id !== "number") throw new Error(JSON.stringify(started));
const list = {cmd:"mchanges --mine --list",shell,login:false};
const pending = await tools.exec_command(list);
if (pending.exit_code !== 0 || pending.output.includes("nested-yielded.txt")) throw new Error(JSON.stringify(pending));
const resumed = await tools.write_stdin({session_id:started.session_id,chars:"done\n",yield_time_ms:5000});
if (resumed.exit_code !== 0) throw new Error(JSON.stringify(resumed));
const seen = await tools.exec_command(list);
if (seen.exit_code !== 0 || seen.output.trim() !== "No captured changes.") throw new Error(JSON.stringify(seen));
text(seen.output);
text("HOST_RESULT_VERIFIED");`, e2eMustMarshalJSON(patch), e2eMustMarshalJSON(bash), e2eMustMarshalJSON(shellWrite), e2eMustMarshalJSON(rejected), e2eMustMarshalJSON(partialWrite), e2eMustMarshalJSON(yieldedWrite)),
		expected:  []string{"No captured changes.", "HOST_RESULT_VERIFIED"},
		finalText: "Nested commands and patch completed.",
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
			environment:   []string{"SHELL=" + bash, "TMPDIR=" + sessionRoot},
			codexArgs:     []string{"-c", `sandbox_mode="danger-full-access"`},
			completedText: provider.finalText,
		})
	}) {
		return
	}
	assertHostFile(t, filepath.Join(workspace, "nested-patch.txt"), "patch-result\n")
	assertHostFile(t, filepath.Join(workspace, "nested-command.txt"), "command-result\n")
	assertHostFile(t, filepath.Join(workspace, "nested-partial.txt"), "partial-result\n")
	assertHostFile(t, filepath.Join(workspace, "nested-yielded.txt"), "yielded-result\n")
	stores, err := filepath.Glob(filepath.Join(sessionRoot, "mekugi-session-*", "change-history"))
	if err != nil || len(stores) != 0 {
		t.Fatalf("nested tools created a capture store: %v: %v", stores, err)
	}
}
