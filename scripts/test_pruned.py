"""Exercise the import guard through the contributor command and Git hook."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CARGO = "codex-rs/Cargo.toml"
PLAN = "codex-rs/core/src/tools/spec_plan.rs"
QUESTION = "codex-rs/core/src/tools/handlers/request_user_input_spec.rs"
PROTOCOL = "codex-rs/app-server-protocol/src/protocol/common.rs"
POLICY = "scripts/pruned-surfaces.toml"
CHECKER = "scripts/check_pruned.py"


class PrunedSurfaceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.write(
            CARGO, '[workspace]\nmembers = ["utils/cli", "exec-server", "ext/*"]\n'
        )
        self.write(
            PLAN,
            "registry.add_with_exposure(RequestUserInputAsyncHandler, exposure);\n",
        )
        self.write(
            QUESTION,
            'const REQUEST_USER_INPUT_ASYNC_TOOL_NAME: &str = "request_user_input_async";\n',
        )
        self.write(PROTOCOL, 'RequestUserInput => "item/tool/requestUserInput" { },\n')
        self.write(
            "codex-rs/tools/src/lib.rs", 'const TUI_CLIENT_NAME: &str = "codex-tui";\n'
        )
        (self.root / "scripts").mkdir()
        for path in (CHECKER, POLICY, "justfile"):
            shutil.copy(ROOT / path, self.root / path)

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)
        return file

    def check(self, *errors):
        result = subprocess.run(
            ["just", "check"], cwd=self.root, text=True, capture_output=True
        )
        self.assertEqual(result.returncode == 0, not errors, result.stderr)
        for error in errors:
            self.assertIn(error, result.stderr)

    def test_paths_and_workspace_entries_are_independent(self):
        self.write("sdk/typescript/package.json", "{}")
        self.write("mekugi-tui/main.go", "")
        for path, filename in (
            ("sdk/python", "pyproject.toml"),
            ("codex-cli", "bin/codex"),
            ("codex-rs/network-proxy", "src/lib.rs"),
        ):
            with self.subTest(path=path):
                self.write(Path(path) / filename, "")
                self.check(path)
                shutil.rmtree(self.root / path)
        original = (self.root / CARGO).read_text()
        for key, member in (
            ("members", "./tui/"),
            ("members", "utils/../cli"),
            ("members", "windows-sandbox-rs/tests/support"),
            ("default-members", "utils/sandbox-summary"),
        ):
            with self.subTest(member=member):
                workspace = "[workspace]\n"
                if key == "default-members":
                    workspace += "members = []\n"
                self.write(CARGO, workspace + f'{key} = ["{member}"]\n')
                self.check(CARGO, key, member)
        self.write(CARGO, original)
        self.check()

    def test_static_tool_and_protocol_declarations(self):
        for path, source, name in (
            (
                QUESTION,
                'pub const REQUEST_USER_INPUT_TOOL_NAME: &str = "request_user_input";',
                "request_user_input",
            ),
            (PLAN, 'ToolName::plain(\n"update_plan"\n)', "update_plan"),
            (
                PLAN,
                'ToolName::namespaced(MULTI_AGENT_V1_NAMESPACE, "send_input")',
                "send_input",
            ),
            (
                "codex-rs/tools/src/js_repl_tool.rs",
                'name: "js_repl_reset".to_string(),',
                "js_repl_reset",
            ),
            (PLAN, 'ToolName::plain(r#"apply_patch"#)', "apply_patch"),
            (PLAN, 'const TOOL_NAME: &str = "sleep";', "sleep"),
            (PLAN, "registry.add(PlanHandler);", "PlanHandler"),
            (
                PLAN,
                "registry.add(ApplyPatchHandler::new(options));",
                "ApplyPatchHandler",
            ),
            (
                PLAN,
                "registry\n.add_with_exposure(\nRequestUserInputHandler { modes }, exposure);",
                "RequestUserInputHandler",
            ),
            (
                PROTOCOL,
                'BedrockSetup => "account/bedrock/setup" { },',
                "account/bedrock/setup",
            ),
            (
                PROTOCOL,
                'ThreadPrepareApprovedPlan => "thread/prepareApprovedPlan" { },',
                "thread/prepareApprovedPlan",
            ),
            (
                PROTOCOL,
                'CollaborationModeList => "collaborationMode/list" { },',
                "collaborationMode/list",
            ),
            (
                PROTOCOL,
                'TurnPlanUpdated => "turn/plan/updated" (v2::TurnPlanUpdatedNotification),',
                "turn/plan/updated",
            ),
            (
                PROTOCOL,
                'PlanDelta =>\n"item/plan/delta" (v2::PlanDeltaNotification),',
                "item/plan/delta",
            ),
        ):
            with self.subTest(source=source):
                file = self.root / path
                original = file.read_text() if file.exists() else ""
                self.write(path, original + source)
                self.check(path, name)
                file.write_text(original)

    def test_compatibility_and_examples(self):
        self.write(
            "codex-rs/core/src/tools/router_tests.rs", 'name: "apply_patch".into(),'
        )
        self.write(
            "codex-rs/change-history/src/store.rs", 'name: "apply_patch".into(),'
        )
        self.write(
            PROTOCOL, '// PlanDelta => "item/plan/delta" (v2::PlanDeltaNotification),'
        )
        self.write(
            PLAN,
            """
// registry.add(PlanHandler);
/* ToolName::plain("update_plan") */
let legacy = "request_user_input";
let example = r#"name: "apply_patch".to_string()"#;
registry.add(WaitAgentHandlerV2);
#[cfg(test)]
mod tests {
    fn negative() { assert!(!visible(ToolName::plain("request_user_input"))); }
}
""",
        )
        self.check()

    def test_bad_inputs(self):
        for path in (CARGO, POLICY):
            file = self.root / path
            original = file.read_text()
            file.unlink()
            self.check(path)
            for text in ("[", "", "tools = []"):
                self.write(path, text)
                self.check(path)
            file.write_text(original)
        (self.root / CHECKER).unlink()
        self.check(CHECKER)

    def test_hook_uses_the_index(self):
        # Stand in for unrelated coverage and Go checks in this partial workspace.
        self.write("scripts/affected.py", "")
        just = self.write(
            "bin/just",
            """#!/bin/sh
if [ "$1" = test-ui-snapshots ]; then exit 0; fi
PATH="$ORIGINAL_PATH" exec just "$@"
""",
        )
        just.chmod(0o755)
        env = {
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "ORIGINAL_PATH": os.environ["PATH"],
            "PATH": str(just.parent) + os.pathsep + os.environ["PATH"],
        }

        def git(*args, check=True):
            return subprocess.run(
                ["git", *args],
                cwd=self.root,
                env=env,
                text=True,
                capture_output=True,
                check=check,
            )

        git("init")
        git("add", "codex-rs", "scripts", "justfile")
        git(
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "base",
        )
        hook = ("-c", f"core.hooksPath={ROOT}/.githooks", "hook", "run", "pre-commit")
        good = (self.root / CARGO).read_text()
        bad = '[workspace]\nmembers = ["cli"]\n'
        for staged, unstaged in ((bad, good), (good + "\n", bad)):
            self.write(CARGO, staged)
            git("add", CARGO)
            self.write(CARGO, unstaged)
            result = git(*hook, check=False)
            self.assertEqual(result.returncode == 0, staged != bad, result.stderr)
            if staged == bad:
                self.assertIn("cli", result.stderr)
            self.assertEqual(git("show", f":{CARGO}").stdout, staged)
            self.assertEqual((self.root / CARGO).read_text(), unstaged)
