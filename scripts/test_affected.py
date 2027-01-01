"""Unit tests for path-scoped verification selection in scripts/affected.py."""

from __future__ import annotations

import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]


def load_affected():
    spec = importlib.util.spec_from_file_location(
        "affected", ROOT / "scripts/affected.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["affected"] = module
    spec.loader.exec_module(module)
    return module


AFFECTED = load_affected()


def make_fixture_repo(root: Path) -> None:
    (root / "mekugi-webui/app/src").mkdir(parents=True)
    (root / "mekugi-webui/app/src/App.svelte").write_text("<div/>\n")
    (root / "mekugi-webui/assets.go").write_text("package webui\n")

    (root / "internal/connector").mkdir(parents=True)
    (root / "internal/connector/connector.go").write_text("package connector\n")
    (root / "mekugi-tui").mkdir(parents=True)
    (root / "go.mod").write_text("module example.com/mekugi\n\ngo 1.27.0\n")
    (root / "mekugi-tui/modules/usage").mkdir(parents=True)
    (root / "mekugi-tui/modules/usage/usage.go").write_text("package usage\n")
    (root / "mekugi-tui/apps/mekugi/internal/launch/testdata").mkdir(parents=True)
    (root / "mekugi-tui/apps/mekugi/internal/launch/launch.go").write_text(
        "package launch\n"
    )
    (root / "mekugi-tui/apps/mekugi/internal/launch/testdata/snap.txt").write_text(
        "ok\n"
    )

    (root / "codex-rs/core/src").mkdir(parents=True)
    (root / "codex-rs/protocol/src").mkdir(parents=True)
    (root / "codex-rs/excluded-crate/src").mkdir(parents=True)
    (root / "codex-rs/Cargo.toml").write_text(
        '[workspace]\nmembers = ["core", "protocol"]\nexclude = ["excluded-crate"]\n'
    )
    (root / "codex-rs/Cargo.lock").write_text("# lock\n")
    (root / "codex-rs/core/Cargo.toml").write_text('[package]\nname = "codex-core"\n')
    (root / "codex-rs/core/src/lib.rs").write_text("")
    (root / "codex-rs/protocol/Cargo.toml").write_text(
        '[package]\nname = "codex-protocol"\n'
    )
    (root / "codex-rs/protocol/src/lib.rs").write_text("")
    (root / "codex-rs/excluded-crate/Cargo.toml").write_text(
        '[package]\nname = "codex-excluded-crate"\n'
    )
    (root / "codex-rs/excluded-crate/src/lib.rs").write_text("")


class CoverageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name).resolve()
        make_fixture_repo(self.repo)
        self.workspace = self.repo / "codex-rs"
        self.core = self.workspace / "core"
        (self.core / "src/tools").mkdir()
        (self.core / "src/tools/new.rs").touch()
        (self.core / "tests/suite").mkdir(parents=True)
        (self.core / "tests/all.rs").write_text("mod suite;")
        (self.core / "tests/suite/mod.rs").write_text(
            '#[path = "old.rs"]\nmod guidance;\nmod upstream;'
        )
        (self.core / "tests/suite/old.rs").touch()
        (self.core / "tests/suite/upstream.rs").touch()
        (self.repo / "scripts").mkdir()
        (self.repo / AFFECTED.COVERAGE_FILE).write_text(
            json.dumps(
                {
                    "other_modules": {"core": ["lib"], "protocol": ["lib"]},
                    "package_tests": [],
                    "retained": [
                        "codex-core:all",
                        "codex-core:all=suite::",
                        "codex-core:all=suite::upstream::",
                    ],
                }
            )
        )
        for context in (
            patch.dict(
                os.environ,
                {"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"},
            ),
            patch.object(AFFECTED, "REPO_ROOT", self.repo),
            patch.object(
                AFFECTED,
                "CONTRACTS",
                (
                    AFFECTED.Contract(
                        ("codex-core:all=suite::guidance::",), ("core/src/tools",)
                    ),
                ),
            ),
        ):
            context.start()
            self.addCleanup(context.stop)
        subprocess.run(["git", "init", "-q", "-b", "main"], cwd=self.repo, check=True)
        subprocess.run(["git", "add", "."], cwd=self.repo, check=True)

    def test_matches_accumulate_at_module_boundaries(self):
        contracts = (
            *AFFECTED.CONTRACTS,
            AFFECTED.Contract(("other:offline",), ("core/src",)),
        )
        with patch.object(AFFECTED, "CONTRACTS", contracts):
            for path in ("tools.rs", "tools/new.rs"):
                plan = AFFECTED.plan_affected([f"codex-rs/core/src/{path}"], self.repo)
                self.assertEqual(
                    plan.contracts(),
                    ["codex-core:all=suite::guidance::", "other:offline"],
                )
            sibling = AFFECTED.plan_affected(
                ["codex-rs/core/src/toolset.rs"], self.repo
            )
            self.assertEqual(sibling.contracts(), ["other:offline"])

    def test_new_boundary_blocks_local_and_ci_selection(self):
        self.assertEqual(AFFECTED.main(["--check-coverage"]), 0)
        (self.core / "src/extra.rs").touch()
        for args in (
            ["--dry-run"],
            ["--native-contracts", "all"],
            ["--native-contracts", "base"],
        ):
            with (
                patch.object(
                    AFFECTED,
                    "collect_changed_files",
                    return_value=["codex-rs/core/src/extra.rs"],
                ),
                patch("sys.stdout", io.StringIO()) as out,
                patch("sys.stderr", io.StringIO()) as errors,
            ):
                self.assertEqual(AFFECTED.main(args), 1)
                self.assertIn("unclassified module: core/src/extra", errors.getvalue())
                self.assertEqual(out.getvalue(), "")

    def test_hook_checks_only_staged_native_coverage(self):
        scripts = self.repo / "scripts"
        (scripts / "selector.py").write_bytes(
            (ROOT / "scripts/affected.py").read_bytes()
        )
        (scripts / "affected.py").write_text(
            "import selector\nfrom selector import Contract\n"
            f"selector.CONTRACTS = {AFFECTED.CONTRACTS!r}\n"
            "raise SystemExit(selector.main())\n"
        )
        # The fixture has no UI or imported surfaces.
        just = self.repo / "just"
        just.write_text("#!/bin/sh\nexit 0\n")
        just.chmod(0o755)

        def git(*args):
            return subprocess.run(
                ["git", *args],
                cwd=self.repo,
                env={
                    **os.environ,
                    "PATH": f"{self.repo}{os.pathsep}{os.environ['PATH']}",
                },
                text=True,
                capture_output=True,
            )

        (self.workspace / "rustfmt.toml").touch()
        git("add", "scripts", "codex-rs/rustfmt.toml").check_returncode()
        git(
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ).check_returncode()
        hook = ("-c", f"core.hooksPath={ROOT}/.githooks", "hook", "run", "pre-commit")
        module = self.core / "src/extra.rs"
        module.write_text("pub struct Extra;\n")
        git("add", module).check_returncode()
        path = self.repo / AFFECTED.COVERAGE_FILE
        original = path.read_text()
        inventory = json.loads(original)
        inventory["other_modules"]["core"].append("extra")
        path.write_text(json.dumps(inventory))
        module.unlink()
        result = git(*hook)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unclassified module: core/src/extra", result.stderr)

        git("add", path).check_returncode()
        path.write_text(original)
        result = git(*hook)
        self.assertEqual(result.returncode, 0, result.stderr)

        git("add", module).check_returncode()
        result = git(*hook)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("stale module: core/src/extra", result.stderr)

    def test_new_workspace_member_target_and_suite(self):
        (self.workspace / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["core", "protocol", "excluded-crate"]\n'
        )
        (self.workspace / "protocol/tests").mkdir()
        (self.workspace / "protocol/tests/wire.rs").touch()
        (self.core / "tests/extra.rs").touch()
        with (self.core / "tests/suite/mod.rs").open("a") as source:
            source.write("\nmod added;")
        (self.core / "tests/suite/added.rs").touch()
        with self.assertRaises(RuntimeError) as error:
            AFFECTED.check_coverage(self.repo)
        for name in (
            "crate: excluded-crate",
            "package test: codex-protocol:wire",
            "suite: codex-core:extra",
            "suite: codex-core:all=suite::added::",
        ):
            self.assertIn("unclassified " + name, str(error.exception))

    def test_deleted_owner_selector_and_exclusion(self):
        (self.core / "src/tools/new.rs").unlink()
        (self.core / "tests/suite/mod.rs").write_text("")
        with self.assertRaises(RuntimeError) as error:
            AFFECTED.check_coverage(self.repo)
        for name in (
            "producer: core/src/tools",
            "contract test: codex-core:all=suite::guidance::",
            "suite: codex-core:all=suite::upstream::",
        ):
            self.assertIn("stale " + name, str(error.exception))


class AffectedPlanTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self._tmp.name)
        make_fixture_repo(self.repo)

    def tearDown(self):
        self._tmp.cleanup()

    def test_webui_only_skips_go_and_cargo(self):
        plan = AFFECTED.plan_affected(
            ["mekugi-webui/app/src/App.svelte", "mekugi-webui/SPEC.md"],
            self.repo,
        )
        self.assertTrue(plan.webui)
        self.assertEqual(plan.go_packages, ())
        self.assertEqual(plan.rust_packages, ())
        self.assertFalse(plan.rust_fallback)
        self.assertEqual(plan.commands(), [["just", "webui-check"]])

    def test_webui_go_file_runs_webui_and_go_package(self):
        plan = AFFECTED.plan_affected(["mekugi-webui/assets.go"], self.repo)
        self.assertEqual(
            plan.commands(),
            [["just", "webui-check"], ["just", "test", "./mekugi-webui"]],
        )

    def test_tui_scoped_packages_skip_cargo_and_webui(self):
        plan = AFFECTED.plan_affected(
            [
                "internal/connector/connector.go",
                "mekugi-tui/modules/usage/usage.go",
                "mekugi-tui/apps/mekugi/internal/launch/testdata/snap.txt",
            ],
            self.repo,
        )
        self.assertFalse(plan.webui)
        self.assertEqual(plan.rust_packages, ())
        self.assertFalse(plan.rust_fallback)
        self.assertEqual(
            plan.commands(),
            [
                [
                    "just",
                    "test",
                    "./internal/connector",
                    "./mekugi-tui/apps/mekugi/internal/launch",
                    "./mekugi-tui/modules/usage",
                ]
            ],
        )

    def test_module_changes_select_all_go_packages(self):
        for changed in (
            ["go.sum"],
            ["go.mod", "mekugi-tui/modules/usage/usage.go"],
            ["mekugi-tui/README.md"],
        ):
            with self.subTest(changed=changed):
                plan = AFFECTED.plan_affected(changed, self.repo)
                self.assertEqual(plan.commands(), [["just", "test", "./..."]])

    def test_rust_single_and_multiple_crates(self):
        ordinary = [
            "just",
            "test-rust",
            "--locked",
            "--fail-fast",
            "-p",
            "codex-protocol",
        ]
        for paths, expected in [
            (["codex-rs/protocol/src/lib.rs"], [ordinary]),
            (["codex-rs/core/src/lib.rs"], [["just", "test-native"]]),
            (
                ["codex-rs/protocol/src/lib.rs", "codex-rs/core/src/lib.rs"],
                [["just", "test-native"], ordinary],
            ),
        ]:
            with self.subTest(paths=paths):
                self.assertEqual(
                    AFFECTED.plan_affected(paths, self.repo).commands(), expected
                )

    def test_producers_select_unchanged_requests_locally_and_in_ci(self):
        expected = [
            "codex-core:all=suite::context_annotations::",
            "codex-core:all=suite::token_budget::",
            "codex-core:first_request_guidance",
        ]
        for producer in (
            "core/src/tools/spec_plan.rs",
            "core/src/session/world_state.rs",
            "core/src/session/new_feature/child.rs",
            "core/src/context/world_state/tools.rs",
            "tools/src/code_mode.rs",
            "code-mode-protocol/src/description.rs",
            "core/src/session/mod.rs",
            "answer-ui/src/figure/discovery.rs",
            "models-manager/models.json",
            "models-manager/prompt.md",
            "models-manager/prompt_stripped.md",
        ):
            with self.subTest(producer=producer):
                paths = [f"codex-rs/{producer}"]
                plan = AFFECTED.plan_affected(paths, ROOT)
                self.assertEqual(
                    [
                        spec
                        for flag, spec in plan.native_tests
                        if flag == "--integration-test"
                    ],
                    expected,
                )
                stdout = io.StringIO()
                with (
                    patch.object(AFFECTED, "check_coverage"),
                    patch.object(AFFECTED, "_git_nul_paths", return_value=paths),
                    patch("sys.stdout", stdout),
                ):
                    self.assertEqual(AFFECTED.main(["--native-contracts", "base"]), 0)
                self.assertEqual(
                    stdout.getvalue().split(),
                    [arg for spec in expected for arg in ("--integration-test", spec)],
                )

    def test_gemini_transport_and_native_producers(self):
        plan = AFFECTED.plan_affected(["internal/gemini/transport.ts"], ROOT)
        self.assertEqual(plan.commands(), [["just", "test-gemini-transport"]])
        for path in (
            "app-server/src/turn_bridge.rs",
            "app-server/src/turn_bridge/tools.rs",
            "code-mode/src/devbox.rs",
            "core/src/gemini/stream.rs",
            "core/src/thread_capabilities.rs",
            "protocol/src/gemini.rs",
            "state/src/runtime/external_backends.rs",
        ):
            with self.subTest(path=path):
                plan = AFFECTED.plan_affected([f"codex-rs/{path}"], ROOT)
                self.assertEqual(
                    plan.contracts(), ["codex-app-server:all=suite::v2::gemini_web::"]
                )

    def test_network_skip_is_not_verification(self):
        with (
            patch.object(AFFECTED, "check_coverage"),
            patch.dict(os.environ, {"CODEX_SANDBOX_NETWORK_DISABLED": "1"}),
            patch.object(
                AFFECTED,
                "collect_changed_files",
                return_value=["codex-rs/models-manager/prompt.md"],
            ),
            patch("sys.stderr", io.StringIO()) as errors,
            patch.object(subprocess, "run") as run,
        ):
            self.assertEqual(AFFECTED.main([]), 1)
            run.assert_not_called()
            self.assertIn("mock servers", errors.getvalue())

    def test_ci_checks_changed_consumers_without_a_producer_edit(self):
        with patch.object(
            AFFECTED,
            "_git_nul_paths",
            return_value=[
                "codex-rs/core/tests/suite/context_annotations.rs",
                "codex-rs/core/tests/snapshots/first_request_guidance__first_request_guidance.snap",
            ],
        ):
            self.assertEqual(
                AFFECTED.ci_contracts("base"),
                [
                    "codex-core:all=suite::context_annotations::",
                    "codex-core:first_request_guidance",
                ],
            )
        periodic = AFFECTED.ci_contracts("all")
        self.assertIn("codex-core:all=suite::scenarios::command_sessions::", periodic)
        self.assertIn("codex-app-server:all=suite::v2::initialize::", periodic)

    def test_combined_prompt_and_snapshot_check_the_whole_target_once(self):
        plan = AFFECTED.plan_affected(
            [
                "codex-rs/models-manager/prompt.md",
                "codex-rs/models-manager/prompt_stripped.md",
                "codex-rs/core/tests/snapshots/first_request_guidance__first_request_guidance.snap",
            ],
            ROOT,
        )
        self.assertEqual(
            sum(
                command.count("codex-core:first_request_guidance")
                for command in plan.commands()
            ),
            1,
        )
        self.assertIn("codex-models-manager", plan.rust_packages)

    def test_changed_runtime_targets_use_native_staging_and_real_module_names(self):
        paths = [
            "codex-rs/core/tests/suite/scenarios_turn_input_agent_message.rs",
            "codex-rs/core/tests/snapshots/first_request_guidance__first_request_guidance.snap",
            "codex-rs/app-server/tests/suite/v2/mod.rs",
            "codex-rs/app-server/tests/suite/v2/profile_list.rs",
            "codex-rs/app-server/tests/suite/v2/mcp_resource/caller_metadata.rs",
            "codex-rs/app-server-subprocess-tests/tests/suite/strict_config.rs",
        ]
        self.assertEqual(
            AFFECTED.plan_affected(paths, ROOT).commands(),
            [
                ["just", "test-native"],
                [
                    "just",
                    "test-native",
                    "--integration-test",
                    "codex-app-server-subprocess-tests:subprocess=suite::strict_config::",
                    "--integration-test",
                    "codex-app-server:all=suite::v2::mcp_resource::caller_metadata::",
                    "--integration-test",
                    "codex-app-server:all=suite::v2::profile_list::",
                    "--integration-test",
                    "codex-core:all=suite::scenarios::turn_input_agent_message::",
                    "--integration-test",
                    "codex-core:first_request_guidance",
                ],
            ],
        )

    def test_agy_profile_inputs_select_drift_check(self):
        for path in (
            "internal/acpbridge/agy_agent.md",
            "internal/acpbridge/agy_agent.md.tmpl",
            "codex-rs/tools/src/code_mode_mcp_contract.rs",
            "codex-rs/code-mode-protocol/src/description.rs",
            "codex-rs/models-manager/prompt_stripped.md",
            "codex-rs/core/src/tools/handlers/shell_spec.rs",
            "codex-rs/core/src/tools/code_mode_mcp_contract.rs",
            "codex-rs/app-server/src/code_mode_mcp/mod.rs",
        ):
            with self.subTest(path=path):
                plan = AFFECTED.plan_affected([path], ROOT)
                self.assertTrue(
                    plan.rust_fallback
                    or (
                        "--bin-test",
                        "codex-app-server:mekugi-app-server=agy_agent_matches_mcp_catalog",
                    )
                    in plan.native_tests
                )

    def test_changed_runtime_library_test_is_not_replaced_by_default_lane(self):
        plan = AFFECTED.plan_affected(
            ["codex-rs/core/src/config/config_tests.rs"], ROOT
        )
        self.assertEqual(
            plan.commands(),
            [
                ["just", "test-native"],
                ["just", "test-native", "--lib-test", "codex-core=config::tests::"],
            ],
        )

    def test_insta_library_snapshot_uses_its_actual_source_not_legacy_namespace(self):
        path = "codex-rs/core/src/session/snapshots/codex_core__codex_tests__fork_startup_context_then_first_turn_diff.snap"
        self.assertIn(
            ["just", "test-native", "--lib-test", "codex-core=session::tests::"],
            AFFECTED.plan_affected([path], ROOT).commands(),
        )

    def test_rust_workspace_level_or_excluded_falls_back_safely(self):
        for changed in (
            ["codex-rs/Cargo.lock"],
            ["codex-rs/.config/nextest.toml"],
            ["codex-rs/excluded-crate/src/lib.rs"],
            ["codex-rs/scripts/helper.py"],
        ):
            with self.subTest(changed=changed):
                plan = AFFECTED.plan_affected(changed, self.repo)
                self.assertTrue(plan.rust_fallback)
                self.assertEqual(plan.commands(), [["just", "test-native"]])

    def test_rust_workspace_file_with_crate_keeps_scoped_crate_tests(self):
        plan = AFFECTED.plan_affected(
            ["codex-rs/Cargo.lock", "codex-rs/protocol/src/lib.rs"],
            self.repo,
        )
        self.assertTrue(plan.rust_fallback)
        self.assertEqual(
            plan.commands(),
            [
                ["just", "test-native"],
                [
                    "just",
                    "test-rust",
                    "--locked",
                    "--fail-fast",
                    "-p",
                    "codex-protocol",
                ],
            ],
        )

    def test_mixed_diff_runs_all_affected_targets(self):
        plan = AFFECTED.plan_affected(
            [
                "mekugi-webui/app/src/App.svelte",
                "mekugi-tui/modules/usage/usage.go",
                "codex-rs/core/src/lib.rs",
            ],
            self.repo,
        )
        self.assertEqual(
            plan.commands(),
            [
                ["just", "webui-check"],
                ["just", "test", "./mekugi-tui/modules/usage"],
                ["just", "test-native"],
            ],
        )

    def test_formal_check_keeps_other_targets_and_runs_once(self):
        paths = [
            "formal/invariants/run_all.sh",
            "formal/invariants/new.smt2",
            "codex-rs/shell-guard/src/lib.rs",
            "codex-rs/change-history/Cargo.toml",
            "mekugi-tui/backends/codex/binding/conversation_questions.go",
            "mekugi-webui/app/src/lib/questions.ts",
        ]
        for path in paths:
            with self.subTest(path=path):
                commands = AFFECTED.plan_affected([path], ROOT).commands("my-just")
                self.assertIn(["my-just", "formal-check"], commands)
                if path.startswith("formal/"):
                    self.assertEqual(len(commands), 1)
        self.assertCountEqual(
            AFFECTED.plan_affected(paths, ROOT).commands(),
            [
                ["just", "formal-check"],
                ["just", "webui-check"],
                ["just", "test", "./mekugi-tui/backends/codex/binding"],
                [
                    "just",
                    "test-rust",
                    "--locked",
                    "--fail-fast",
                    "-p",
                    "codex-change-history",
                    "-p",
                    "codex-shell-guard",
                ],
            ],
        )

    def test_formal_hook_checks_only_staged_proofs(self):
        env = {
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "PATH": str(self.repo) + os.pathsep + os.environ["PATH"],
        }
        just = self.repo / "just"
        just.write_text(
            "#!/bin/sh\n"
            'if [ "$1" = formal-check ]; then cat formal/example.smt2; '
            "grep -qx valid formal/example.smt2; fi\n"
        )
        just.chmod(0o755)

        def git(*args):
            return subprocess.run(
                ["git", *args], cwd=self.repo, env=env, text=True, capture_output=True
            )

        git("init").check_returncode()
        hook = ("-c", f"core.hooksPath={ROOT}/.githooks", "hook", "run", "pre-commit")
        proof = self.repo / "formal/example.smt2"
        proof.parent.mkdir()
        proof.write_text("invalid\n")
        git("add", "go.mod").check_returncode()
        git(*hook).check_returncode()

        git("add", "formal").check_returncode()
        proof.write_text("valid\n")
        result = git(*hook)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid", result.stderr)

        git("add", "formal").check_returncode()
        proof.write_text("invalid\n")
        result = git(*hook)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr, "")

        verbose = subprocess.run(
            ["git", *hook],
            cwd=self.repo,
            env={**env, "RTK": ""},
            text=True,
            capture_output=True,
        )
        self.assertEqual(verbose.returncode, 0, verbose.stderr)
        self.assertIn("valid\n", verbose.stderr)

    def test_unrelated_files_produce_no_commands(self):
        plan = AFFECTED.plan_affected(["README.md", "docs/index.md"], self.repo)
        self.assertEqual(plan.commands(), [])

    def test_recipe_and_native_harness_changes_run_their_consumers(self):
        plan = AFFECTED.plan_affected(
            ["justfile", "./.github/scripts/native-keys.py"], ROOT
        )
        self.assertIn("./mekugi-tui/apps/mekugi/cmd/workspace", plan.go_packages)
        self.assertIn(
            ["python3", ".github/scripts/test_native_cache.py"], plan.commands()
        )

    def test_main_no_targets_prints_message_and_exits_zero(self):
        stdout = io.StringIO()
        with (
            patch.object(AFFECTED, "collect_changed_files", return_value=["README.md"]),
            patch.object(AFFECTED, "REPO_ROOT", self.repo),
            patch("sys.stdout", stdout),
        ):
            code = AFFECTED.main(["origin/main"])
        self.assertEqual(code, 0)
        self.assertIn("No affected verification targets", stdout.getvalue())

    def test_main_dry_run_accepts_flag_without_base(self):
        stdout = io.StringIO()
        with (
            patch.object(
                AFFECTED,
                "collect_changed_files",
                return_value=["mekugi-webui/app/src/App.svelte"],
            ) as collect,
            patch.object(AFFECTED, "REPO_ROOT", self.repo),
            patch("sys.stdout", stdout),
        ):
            code = AFFECTED.main(["--dry-run"])
        self.assertEqual(code, 0)
        collect.assert_called_once_with(self.repo, "origin/main")
        self.assertIn("[dry-run] just webui-check", stdout.getvalue())

    def test_real_repo_crate_and_go_package_mapping(self):
        plan = AFFECTED.plan_affected(
            [
                "codex-rs/core/src/lib.rs",
                "codex-rs/app-server/src/main.rs",
                "mekugi-tui/modules/usage/presentation/status.go",
            ],
            ROOT,
        )
        self.assertEqual(
            plan.commands(),
            [
                ["just", "test", "./mekugi-tui/modules/usage/presentation"],
                ["just", "test-native"],
            ],
        )

    def test_python310_toml_fallback_parses_package_and_excludes(self):
        (self.repo / "codex-rs/protocol/Cargo.toml").write_text(
            '[package]\n"name" = "codex-protocol"\n\n[[bin]]\nname = "protocol-bin"\n'
        )
        with patch.object(AFFECTED, "tomllib", None):
            plan = AFFECTED.plan_affected(
                ["codex-rs/protocol/src/lib.rs"],
                self.repo,
            )
            self.assertEqual(
                plan.commands(),
                [
                    [
                        "just",
                        "test-rust",
                        "--locked",
                        "--fail-fast",
                        "-p",
                        "codex-protocol",
                    ]
                ],
            )
            excluded = AFFECTED.plan_affected(
                ["codex-rs/excluded-crate/src/lib.rs"], self.repo
            )
            self.assertTrue(excluded.rust_fallback)
            self.assertIsNone(
                AFFECTED._read_package_name(
                    '[package]\nversion = "0.1.0"\n\n[[bin]]\nname = "only-bin"\n'
                )
            )

    def test_collect_changed_files_catches_committed_staged_unstaged_and_untracked(
        self,
    ):
        def git(*args: str) -> None:
            subprocess.run(
                ["git", *args],
                cwd=self.repo,
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                env={
                    "GIT_AUTHOR_NAME": "Test",
                    "GIT_AUTHOR_EMAIL": "test@example.com",
                    "GIT_COMMITTER_NAME": "Test",
                    "GIT_COMMITTER_EMAIL": "test@example.com",
                    "GIT_CONFIG_NOSYSTEM": "1",
                    "GIT_CONFIG_GLOBAL": "/dev/null",
                    "PATH": "/usr/bin:/bin:/usr/local/bin",
                },
            )

        git("init", "-b", "main")
        git("add", ".")
        git("commit", "-m", "base")
        git("checkout", "-b", "feat")

        # Committed change
        (self.repo / "codex-rs/core/src/lib.rs").write_text("// committed\n")
        git("add", "codex-rs/core/src/lib.rs")
        git("commit", "-m", "committed")

        # Staged change
        (self.repo / "mekugi-tui/modules/usage/usage.go").write_text(
            "package usage\n// staged\n"
        )
        git("add", "mekugi-tui/modules/usage/usage.go")

        # Unstaged change
        (self.repo / "mekugi-webui/app/src/App.svelte").write_text("<span>hi</span>\n")

        # Untracked file
        (self.repo / "codex-rs/protocol/src/new_file.rs").write_text("// new\n")

        changed = AFFECTED.collect_changed_files(self.repo, "main")
        self.assertEqual(
            changed,
            [
                "codex-rs/core/src/lib.rs",
                "codex-rs/protocol/src/new_file.rs",
                "mekugi-tui/modules/usage/usage.go",
                "mekugi-webui/app/src/App.svelte",
            ],
        )

    def test_collect_changed_files_reports_both_sides_of_rename(self):
        def git(*args: str) -> None:
            subprocess.run(
                ["git", *args],
                cwd=self.repo,
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                env={
                    "GIT_AUTHOR_NAME": "Test",
                    "GIT_AUTHOR_EMAIL": "test@example.com",
                    "GIT_COMMITTER_NAME": "Test",
                    "GIT_COMMITTER_EMAIL": "test@example.com",
                    "GIT_CONFIG_NOSYSTEM": "1",
                    "GIT_CONFIG_GLOBAL": "/dev/null",
                    "PATH": "/usr/bin:/bin:/usr/local/bin",
                },
            )

        (self.repo / "codex-rs/core/src/moved.rs").write_text("pub fn moved() {}\n")
        git("init", "-b", "main")
        git("add", ".")
        git("commit", "-m", "base")
        git("checkout", "-b", "feat")
        git("mv", "codex-rs/core/src/moved.rs", "codex-rs/protocol/src/moved.rs")

        changed = AFFECTED.collect_changed_files(self.repo, "main")
        self.assertEqual(
            changed,
            ["codex-rs/core/src/moved.rs", "codex-rs/protocol/src/moved.rs"],
        )

    def test_protocol_schema_changes_trigger_go_contract_and_webui(self) -> None:
        (self.repo / "codex-rs/app-server-protocol/Cargo.toml").parent.mkdir(
            parents=True, exist_ok=True
        )
        (self.repo / "codex-rs/app-server-protocol/Cargo.toml").write_text(
            '[package]\nname = "codex-app-server-protocol"\n'
        )
        plan = AFFECTED.plan_affected(
            [
                "codex-rs/app-server-protocol/schema/json/ClientRequest.json",
                "codex-rs/app-server-protocol/schema/typescript/ClientRequest.ts",
            ],
            self.repo,
        )
        self.assertTrue(plan.webui)
        self.assertIn("./mekugi-tui/apps/mekugi/internal/launch", plan.go_packages)
        self.assertIn("./mekugi-tui/backends/codex/binding", plan.go_packages)
        self.assertIn("codex-app-server-protocol", plan.rust_packages)

        exp_plan = AFFECTED.plan_affected(
            [
                "codex-rs/app-server-protocol/schema/precomputed/app-server-exports-experimental.json.zst",
            ],
            self.repo,
        )
        self.assertIn(
            ("--integration-test", "codex-app-server:all=suite::v2::initialize::"),
            exp_plan.native_tests,
        )
        self.assertFalse(exp_plan.webui)
        self.assertIn("./mekugi-tui/apps/mekugi/internal/launch", exp_plan.go_packages)
        self.assertIn("./mekugi-tui/backends/codex/binding", exp_plan.go_packages)
        self.assertIn("codex-app-server-protocol", exp_plan.rust_packages)


if __name__ == "__main__":
    unittest.main()
