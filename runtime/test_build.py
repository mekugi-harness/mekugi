"""Native runner routing checks, without a Rust build or dependency download."""

import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("native_build", Path(__file__).with_name("build.py"))
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class CargoEnvironmentTests(unittest.TestCase):
    def run_cargo(self, args, env):
        env_with_raw = {"RTK": "", **env}
        original = dict(env_with_raw)
        with patch.object(build.subprocess, "run") as run:
            build.run(args, env_with_raw)
        self.assertEqual(env_with_raw, original)
        self.assertEqual(run.call_args.kwargs["cwd"], build.RUST)
        self.assertTrue(run.call_args.kwargs["check"])
        returned_env = dict(run.call_args.kwargs["env"])
        returned_env.pop("RTK", None)
        return run.call_args.args[0], returned_env

    def test_configured_defaults_do_not_add_overrides(self):
        args = ["cargo", "check", "--locked"]
        command, env = self.run_cargo(args, {"OPENSSL_STATIC": "1"})
        self.assertEqual(command, args)
        self.assertEqual(env, {"OPENSSL_STATIC": "1"})

    def test_environment_overrides_use_options_before_test_filter(self):
        args = ["cargo", "test", "--locked", "--", "--target-dir=filter"]
        command, env = self.run_cargo(args, {
            "CARGO_TARGET_DIR": "relative-target", "CARGO_INCREMENTAL": "0",
        })
        self.assertEqual(command, [
            "cargo", "--config", "build.incremental=false", "test", "--locked",
            "--target-dir", "relative-target", "--", "--target-dir=filter",
        ])
        self.assertEqual(env, {})

    def test_release_lto_preserves_cargo_value_types(self):
        for value, rendered in [
            ("off", '"off"'), ("false", "false"), ("true", "true"),
            ("thin", '"thin"'), ("fat", '"fat"'),
        ]:
            with self.subTest(value=value):
                command, env = self.run_cargo(
                    ["cargo", "build", "--release"], {"CARGO_PROFILE_RELEASE_LTO": value}
                )
                self.assertEqual(command, [
                    "cargo", "--config", f"profile.release.lto={rendered}", "build", "--release",
                ])
                self.assertEqual(env, {})

    def test_explicit_target_flag_wins_over_environment(self):
        for flag in (["--target-dir", "selected"], ["--target-dir=selected"]):
            with self.subTest(flag=flag):
                args = ["cargo", "check", *flag]
                command, env = self.run_cargo(args, {"CARGO_TARGET_DIR": "unused"})
                self.assertEqual(command, args)
                self.assertEqual(env, {})

    def test_nextest_reuse_build_does_not_append_target_dir_from_environment(self):
        args = [
            "cargo", "nextest", "run",
            "--cargo-metadata", "/tmp/meta.json",
            "--binaries-metadata", "/tmp/bins.json",
        ]
        command, env = self.run_cargo(args, {"CARGO_TARGET_DIR": "unused"})
        self.assertEqual(command, args)
        self.assertEqual(env, {})

    def test_incremental_environment_wins_over_caller_config(self):
        for value, setting in [("0", "false"), ("1", "true")]:
            with self.subTest(value=value):
                opposite = "true" if value == "0" else "false"
                args = ["cargo", "check", "--config", f"build.incremental={opposite}"]
                command, env = self.run_cargo(args, {"CARGO_INCREMENTAL": value})
                self.assertEqual(command, [*args, "--config", f"build.incremental={setting}"])
                self.assertEqual(env, {})

    def test_other_environment_values_remain_cargos_responsibility(self):
        args = ["cargo", "check"]
        command, env = self.run_cargo(args, {"CARGO_INCREMENTAL": "invalid"})
        self.assertEqual(command, args)
        self.assertEqual(env, {"CARGO_INCREMENTAL": "invalid"})

    def test_compact_mode_selection_and_flags(self):
        self.assertTrue(build.is_compact({}))
        self.assertTrue(build.is_compact({"RTK": "rtk"}))
        self.assertTrue(build.is_compact({"RTK": "1", "CI": "true"}))
        self.assertFalse(build.is_compact({"RTK": ""}))
        self.assertFalse(build.is_compact({"CI": "true"}))

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "check", "--locked"], {})
        self.assertEqual(run.call_args.args[0], ["cargo", "check", "--locked", "-q"])

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "check", "--locked", "-v"], {})
        self.assertEqual(run.call_args.args[0], ["cargo", "check", "--locked", "-v"])

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "clippy", "--locked", "--tests", "--", "-D", "warnings"], {})
        self.assertEqual(
            run.call_args.args[0],
            ["cargo", "clippy", "--locked", "--tests", "-q", "--", "-D", "warnings"],
        )

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "clippy", "--locked", "--tests", "-v", "--", "-D", "warnings"], {})
        self.assertEqual(
            run.call_args.args[0],
            ["cargo", "clippy", "--locked", "--tests", "-v", "--", "-D", "warnings"],
        )

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "clippy", "--locked", "--tests", "--", "-D", "warnings"], {"RTK": ""})
        self.assertEqual(
            run.call_args.args[0],
            ["cargo", "clippy", "--locked", "--tests", "--", "-D", "warnings"],
        )

        with patch.object(build.subprocess, "run") as run:
            build.run(["cargo", "nextest", "run", "--no-run", "-p", "foo"], {})
        self.assertEqual(run.call_args.args[0], ["cargo", "nextest", "run", "--no-run", "-p", "foo", "--cargo-quiet"])

        with patch.object(build, "_run_compact_nextest") as run_nextest:
            build.run(["cargo", "nextest", "run", "-p", "foo", "--", "bar"], {})
        self.assertEqual(run_nextest.call_args.args[0], [
            "cargo", "nextest", "run", "-p", "foo",
            "--cargo-quiet", "--status-level", "fail",
            "--final-status-level", "fail", "--show-progress=none",
            "--", "bar",
        ])

        with patch.object(build, "_run_compact_nextest") as run_nextest:
            build.run([
                "cargo", "nextest", "run",
                "--cargo-metadata", "/tmp/meta.json",
                "--binaries-metadata", "/tmp/bins.json",
            ], {})
        self.assertEqual(run_nextest.call_args.args[0], [
            "cargo", "nextest", "run",
            "--cargo-metadata", "/tmp/meta.json",
            "--binaries-metadata", "/tmp/bins.json",
            "--status-level", "fail",
            "--final-status-level", "fail", "--show-progress=none",
        ])

        with patch.object(build.subprocess, "run") as run:
            build.run([
                "cargo", "nextest", "list",
                "--list-type", "binaries-only", "--message-format", "json",
                "-p", "foo",
            ], {})
        self.assertEqual(run.call_args.args[0], [
            "cargo", "nextest", "list",
            "--list-type", "binaries-only", "--message-format", "json",
            "-p", "foo", "--cargo-quiet",
        ])

        for override_args, override_env in [
            (["cargo", "nextest", "run", "--status-level", "pass"], {}),
            (["cargo", "nextest", "run", "--no-capture"], {}),
            (["cargo", "nextest", "run", "-p", "foo"], {"NEXTEST_STATUS_LEVEL": "pass"}),
        ]:
            with self.subTest(args=override_args, env=override_env):
                with patch.object(build.subprocess, "run") as run:
                    build.run(override_args, override_env)
                self.assertEqual(run.call_args.args[0], override_args)

        with patch.object(build, "_run_compact_cargo_test") as run_test:
            build.run(["cargo", "test", "-p", "foo", "--", "filter"], {})
        self.assertEqual(run_test.call_args.args[0], ["cargo", "test", "-p", "foo", "-q", "--", "filter"])

        for override_args in (
            ["cargo", "test", "-p", "foo", "--", "--nocapture"],
            ["cargo", "test", "-p", "foo", "--", "--list"],
            ["cargo", "test", "-p", "foo", "-v"],
        ):
            with self.subTest(args=override_args):
                with patch.object(build.subprocess, "run") as run:
                    build.run(override_args, {})
                self.assertEqual(run.call_args.args[0], override_args)

    def test_compact_nextest_stream_summarizes_pass_and_preserves_failures(self):
        script = (
            "import sys\n"
            "sys.stderr.write(sys.argv[1])\n"
            "sys.exit(int(sys.argv[2]))\n"
        )
        passing = (
            "warning: unused helper\n"
            "────────────\n"
            " Nextest run ID abc with nextest profile: local\n"
            "    Starting 30 tests across 1 binary\n"
            "────────────\n"
            "     Summary [   0.112s] 30 tests run: 30 passed, 0 skipped\n"
        )
        buf = io.StringIO()
        with patch.object(sys, "stderr", buf):
            build._run_compact_nextest([sys.executable, "-c", script, passing, "0"], os.environ)
        self.assertEqual(
            buf.getvalue(),
            "warning: unused helper\nSummary [   0.112s] 30 tests run: 30 passed, 0 skipped\n",
        )

        failing = (
            "────────────\n"
            " Nextest run ID abc with nextest profile: local\n"
            "    Starting 2 tests across 1 binary\n"
            "        FAIL [   0.004s] pkg tests::boom\n"
            "  stdout ───\n"
            "    ────────────\n"
            "     Nextest run ID nested-inside-failure\n"
            "    actionable diagnostic\n"
            "────────────\n"
            "     Summary [   0.005s] 2 tests run: 1 passed, 1 failed, 0 skipped\n"
        )
        buf = io.StringIO()
        with patch.object(sys, "stderr", buf):
            with self.assertRaises(subprocess.CalledProcessError) as ctx:
                build._run_compact_nextest([sys.executable, "-c", script, failing, "100"], os.environ)
        self.assertEqual(ctx.exception.returncode, 100)
        self.assertIn("FAIL [   0.004s] pkg tests::boom", buf.getvalue())
        self.assertIn("Nextest run ID nested-inside-failure", buf.getvalue())
        self.assertIn("actionable diagnostic", buf.getvalue())
        self.assertNotIn("Nextest run ID abc", buf.getvalue())

    def test_compact_cargo_test_stream_summarizes_pass_and_preserves_failures(self):
        script = (
            "import sys\n"
            "sys.stdout.write(sys.argv[1])\n"
            "sys.exit(int(sys.argv[2]))\n"
        )
        passing = (
            "\nrunning 3 tests\n..i\n"
            "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 5 filtered out; finished in 0.12s\n"
            "\nrunning 1 test\n.\n"
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s\n"
        )
        buf = io.StringIO()
        with patch.object(sys, "stdout", buf):
            build._run_compact_cargo_test([sys.executable, "-c", script, passing, "0"], os.environ)
        self.assertEqual(buf.getvalue(), "Rust tests: 3 passed, 1 ignored, 5 filtered out [0.15s]\n")

        failing = (
            "\nrunning 2 tests\n. 1/2\n"
            "tests::fail_one --- FAILED\n\n"
            "failures:\n\n"
            "---- tests::fail_one stdout ----\n"
            "running 1 test\n"
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
            "assertion failed\n\n"
            "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
        )
        buf = io.StringIO()
        with patch.object(sys, "stdout", buf):
            with self.assertRaises(subprocess.CalledProcessError) as ctx:
                build._run_compact_cargo_test([sys.executable, "-c", script, failing, "101"], os.environ)
        self.assertEqual(ctx.exception.returncode, 101)
        self.assertIn("tests::fail_one --- FAILED", buf.getvalue())
        self.assertIn("running 1 test\ntest result: ok. 1 passed", buf.getvalue())
        self.assertIn("assertion failed", buf.getvalue())
        self.assertNotIn("running 2 tests", buf.getvalue())


class NativeRunnerTests(unittest.TestCase):
    def setUp(self):
        # No real build takes place. Low-space cases supply their own usage.
        usage = patch.object(build.shutil, "disk_usage", return_value=SimpleNamespace(free=8 * 1024**3))
        usage.start()
        self.addCleanup(usage.stop)
        self.enterContext(patch.object(
            build, "_bundle_gemini",
            side_effect=lambda dst: (dst / "gemini-web.ts").write_bytes(b"fixture"),
        ))

    def test_replace_read_only_binaries_after_both_copies_succeed(self):
        binaries = [("codex-app-server", "mekugi-app-server"), ("codex-code-mode-host", "codex-code-mode-host")]
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory)
            output = source / "output"
            output.mkdir()
            for _, name in binaries:
                (output / name).write_text("old")
                (output / name).chmod(0o555)
            server, host = (name for _, name in binaries)
            (source / server).write_text("new server")
            (source / server).chmod(0o555)
            with self.assertRaises(FileNotFoundError):
                build._stage_binaries(source, output, binaries)
            self.assertEqual({p.name: p.read_text() for p in output.iterdir()}, {server: "old", host: "old"})

            (source / host).write_text("new host")
            (source / host).chmod(0o555)
            with (output / server).open() as old_server, (output / host).open() as old_host:
                build._stage_binaries(source, output, binaries)
                self.assertEqual((old_server.read(), old_host.read()), ("old", "old"))
            for _, name in binaries:
                self.assertEqual((output / name).read_bytes(), (source / name).read_bytes())
                self.assertEqual((output / name).stat().st_mode & 0o777, 0o555)


    def run_action(self, *arguments, stack=None, target_config="shared-target", target_env=None, release_lto=None, repeat_lto=None, repeat_revision=None, release_codegen_units=None, nextest=False, package="runner-test"):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "codex-rs"
            rust.mkdir()
            (rust / "Cargo.toml").write_text(f'[package]\nname = "{package}"\nversion = "0.1.0"\nedition = "2021"\n')
            (rust / "src").mkdir()
            (rust / "src/lib.rs").touch()
            (rust / "src/main.rs").touch()
            (rust / "tests").mkdir()
            (rust / "tests/scenario.rs").touch()
            (rust / "Cargo.lock").write_text('version = 4\n\n[[package]]\nname = "runner-test"\nversion = "0.1.0"\n')
            cargo_home = root / "cargo-home"
            cargo_home.mkdir()
            if target_config is not None:
                (cargo_home / "config.toml").write_text(f'[build]\ntarget-dir = {json.dumps(target_config)}\n')
            expected_target = Path(target_env) if target_env is not None else (
                Path(target_config) if target_config is not None else rust / "target"
            )
            if not expected_target.is_absolute():
                # Environment paths are cwd-relative; config paths are relative
                # to the directory containing CARGO_HOME.
                expected_target = (rust if target_env is not None else root) / expected_target
            targets = ModuleType("codex_package.targets")
            targets.TARGET_SPECS = {"x86_64-unknown-linux-gnu": SimpleNamespace(is_linux=True)}
            v8 = ModuleType("codex_package.v8")
            # Exercise Cargo, not the developer's checkout-specific cargo launcher.
            cargo_bin = Path(build.subprocess.check_output(
                ["rustup", "which", "cargo"], cwd=build.RUST, text=True,
            ).strip()).parent
            environment = {"PATH": str(cargo_bin) + os.pathsep + os.environ["PATH"], "CARGO_HOME": str(cargo_home), "BASH_ENV": "hook"}
            if target_env is not None:
                environment["CARGO_TARGET_DIR"] = target_env
            if stack is not None:
                environment["RUST_MIN_STACK"] = stack
            if release_lto is not None:
                environment["CARGO_PROFILE_RELEASE_LTO"] = release_lto
            if release_codegen_units is not None:
                environment["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = release_codegen_units
            output = root / "output"
            # Wrapper flags precede the separator; Cargo arguments remain untouched.
            argv = ["build.py", arguments[0], "--output", str(output), *arguments[1:]]
            if arguments[0] == "package":
                argv.extend(["--archive", str(root / "native.tar.gz")])
            check_output = build.subprocess.check_output

            revision = b"test-revision"

            def compiler_or_metadata(command, **kwargs):
                if command[0] == "rustc":
                    return "host: x86_64-unknown-linux-gnu\n"
                if command[:2] == ["git", "describe"]:
                    return revision
                if command[0] == "git":
                    return b""
                return check_output(command, **kwargs)

            with (
                patch.object(build, "RUST", rust),
                patch.object(build, "CODEX", root),
                patch.object(sys, "argv", argv),
                patch.object(sys, "path", sys.path.copy()),
                patch.dict(os.environ, environment, clear=True),
                patch.dict(sys.modules, {"codex_package.targets": targets, "codex_package.v8": v8}),
                patch.object(build.subprocess, "check_output", side_effect=compiler_or_metadata),
                patch.object(v8, "resolve_codex_v8_cargo_env", create=True, return_value={"RUSTY_V8_ARCHIVE": "pinned-v8"}) as resolve_v8,
                patch.object(build, "run") as run,
                patch.object(build.shutil, "copy2", side_effect=lambda src, dst: dst.write_bytes(b"staged")) as copy,
                patch.object(build.shutil, "which", return_value="/usr/bin/cargo-nextest" if nextest else None),
                patch.object(build.tarfile, "open"),
            ):
                build.main()
                if repeat_revision is not None:
                    revision = repeat_revision
                    build.main()
                if repeat_lto is not None:
                    os.environ["CARGO_PROFILE_RELEASE_LTO"] = repeat_lto
                    build.main()
                self.assertEqual(resolve_v8.call_args.kwargs["cache_root"], expected_target / "v8-artifacts")
                for call in run.call_args_list:
                    self.assertEqual(call.args[1].get("CARGO_TARGET_DIR"), target_env)
                for call in copy.call_args_list:
                    if call.args[0].name != "models.json":
                        profile = run.call_args_list[0].args[0][4]
                        profile_dir = "debug" if profile == "dev" else profile
                        self.assertEqual(call.args[0].parent, expected_target / profile_dir)
                if expected_target != rust / "target":
                    self.assertFalse((rust / "target").exists())
                return run.call_args_list, copy.call_count, output if output.exists() else None

    def test_focused_test_skips_runtime_build_and_preserves_filter(self):
        calls, copies, output = self.run_action("test", "--", "-p", "codex-core", "--lib", "--", "capture_delivery")
        self.assertEqual(len(calls), 1)
        command, env = calls[0].args
        self.assertEqual(command, ["cargo", "test", "--locked", "--profile", "dev-small", "-p", "codex-core", "--lib", "--", "capture_delivery"])
        self.assertEqual(env["RUST_MIN_STACK"], "8388608")
        self.assertEqual(env["OPENSSL_STATIC"], "1")
        self.assertEqual(env["RUSTY_V8_ARCHIVE"], "pinned-v8")
        self.assertNotIn("BASH_ENV", env)
        self.assertEqual(copies, 0)
        self.assertFalse(output)

    def test_runtime_and_filtered_libraries_batch(self):
        calls, copies, _ = self.run_action(
            "test", "--lib-test", "runner-test=one", "--lib-test", "runner-test=two",
            "--integration-test", "runner-test:scenario=integration",
            "--bin-test", "runner-test:runner-test",
        )
        self.assertEqual(copies, 3)
        stage, *tests = (call.args[0] for call in calls)
        self.assertIn("core_test_support", stage)
        self.assertEqual(stage[stage.index("--features") + 1], "tokio/test-util")
        self.assertNotIn("--test", stage)
        self.assertNotIn("exec-server", stage)
        self.assertEqual([
            (cmd[cmd.index("-p"):cmd.index("--")], json.loads(cmd[-2])) for cmd in tests
        ], [
            (["-p", "runner-test", "--lib"], {"runner-test": ["one", "two"]}),
            (["-p", "runner-test", "--bin", "runner-test"], {"runner-test": [""]}),
            (["-p", "runner-test", "--test", "scenario"], {"runner-test": ["integration"]}),
        ])

    def test_staged_runtime_tests_get_helpers_and_isolated_home(self):
        for package, selectors in [
            ("codex-app-server", ["--integration-test", "codex-app-server:scenario=example"]),
            ("codex-core", ["--lib-test", "codex-core=example"]),
        ]:
            with self.subTest(package=package):
                calls, _, _ = self.run_action("test", *selectors, nextest=True, package=package)
                build_command, compile_env = calls[0].args
                self.assertIn("test_stdio_server", build_command)
                self.assertIn("exec-server", build_command)
                _, suite_env = calls[-1].args
                for binary in ("exec-server", "test_stdio_server"):
                    key = f"CARGO_BIN_EXE_{binary}"
                    self.assertNotIn(key, compile_env)
                    self.assertEqual(Path(suite_env[key]).name, binary)
                self.assertEqual(Path(suite_env["HOME"]).name, "test-home")

    def test_check_uses_metadata_only_command_without_packaging(self):
        for args, selectors in [
            ([], ["-p", "codex-app-server", "-p", "codex-app-server-subprocess-tests",
                  "-p", "codex-core", "-p", "codex-models-manager", "-p", "codex-prompts",
                  "-p", "codex-features", "--tests"]),
            (["--", "-p", "codex-core", "--tests"], ["-p", "codex-core", "--tests"]),
        ]:
            with self.subTest(args=args):
                calls, copies, output = self.run_action("check", *args)
                self.assertEqual(calls[0].args[0], ["cargo", "check", "--locked", "--profile", "dev-small", *selectors])
                self.assertEqual(len(calls), 1)
                self.assertEqual(copies, 0)
                self.assertFalse(output)

    def test_default_regression_suite_keeps_runtime_helpers(self):
        calls, copies, output = self.run_action("test", "--profile", "")
        selection = ["--locked", "--profile", "dev-small", "-p", "codex-app-server",
                     "-p", "codex-code-mode-host",
                     "-p", "codex-app-server-subprocess-tests"]
        build_cmd, compile_env = calls[0].args
        self.assertEqual(build_cmd, ["cargo", "build", *selection, "--bin", "mekugi-app-server",
                                     "--bin", "codex-code-mode-host",
                                     "--bin", "exec-server",
                                     "-p", "codex-rmcp-client", "--bin", "test_stdio_server",
                                     "--test", "subprocess"])
        self.assertEqual(calls[1].args[0], ["cargo", "test", *selection, "--bin", "mekugi-app-server"])
        self.assertEqual(copies, 3)
        lib_suites = [call.args[0] for call in calls if "--lib" in call.args[0]]
        self.assertEqual(
            [cmd[5:] for cmd in lib_suites],
            [
                ["-p", "codex-models-manager", "-p", "codex-features", "-p", "codex-prompts", "--lib"],
                ["-p", "codex-core", "--lib", "--", "context_sources::tests", "mekugi_guidance::tests"],
            ],
        )
        core_integration = next(
            call.args[0] for call in calls
            if call.args[0][1] == "test" and "first_request_guidance" in call.args[0]
        )
        self.assertEqual(
            core_integration[5:],
            ["-p", "codex-core", "--test", "first_request_guidance"],
        )
        run_suite, suite_env = next(call.args for call in calls
                                   if call.args[0][1] == "test" and "subprocess" in call.args[0])
        self.assertEqual(run_suite, ["cargo", "test", *selection, "--test", "subprocess"])
        for name in ("mekugi-app-server", "codex-code-mode-host"):
            key = f"CARGO_BIN_EXE_{name}"
            self.assertNotIn(key, compile_env)
            self.assertEqual(suite_env[key], str(output / name))
        self.assertNotIn("CARGO_BIN_EXE_exec-server", compile_env)
        self.assertEqual(Path(suite_env["CARGO_BIN_EXE_exec-server"]),
                         output.parent / "shared-target/dev-small/exec-server")

    def test_filtered_integration_uses_staged_pair_only_during_execution(self):
        test_filter = "websocket"
        calls, copies, output = self.run_action("test", "--test-filter", test_filter)
        self.assertEqual([call.args[0][1] for call in calls], ["build", "test"])
        self.assertEqual(copies, 3)
        compile_cmd, compile_env = calls[0].args
        run_cmd, run_env = calls[1].args
        targets = ["--test", "subprocess", "--test", "all"]
        self.assertEqual(compile_cmd[-4:], targets)
        self.assertEqual(run_cmd, ["cargo", "test", *compile_cmd[2:compile_cmd.index("--bin")],
                                   *targets, "--", test_filter])
        for name in ("mekugi-app-server", "codex-code-mode-host"):
            key = f"CARGO_BIN_EXE_{name}"
            self.assertNotIn(key, compile_env)
            self.assertEqual(run_env[key], str(output / name))

    def test_nextest_used_when_available(self):
        calls, copies, output = self.run_action("test", nextest=True)
        packages = ["-p", "codex-app-server", "-p", "codex-code-mode-host",
                    "-p", "codex-app-server-subprocess-tests"]
        list_prefix = ["cargo", "nextest", "list", "--list-type", "binaries-only",
                       "--message-format", "json", "--locked", "--cargo-profile",
                       "dev-small", "--target-dir"]
        selection = [*list_prefix, str(output.parent / "shared-target"), *packages]
        self.assertEqual(copies, 3)
        commands = [call.args[0] for call in calls]
        self.assertEqual(
            calls[1].args[0][-13:],
            [
                "-p", "codex-models-manager", "-p", "codex-features", "-p", "codex-prompts",
                "-p", "codex-core", "--lib", "--test", "first_request_guidance", "-E",
                (
                    "package(codex-models-manager) | package(codex-features) | package(codex-prompts) | "
                    "(package(codex-core) & (test(~context_sources::tests) | test(~mekugi_guidance::tests))) | "
                    "binary_id(codex-core::first_request_guidance)"
                ),
            ],
        )
        self.assertFalse(any("all" in call.args[0] for call in calls))
        self.assertIn([*selection, "--bin", "mekugi-app-server", "--test", "subprocess"], commands)
        list_call = calls[2]
        run_call = calls[3]
        self.assertNotIn("CARGO_BIN_EXE_mekugi-app-server", list_call.args[1])
        self.assertIsNotNone(list_call.kwargs.get("stdout_path"))
        self.assertEqual(run_call.args[0][:5], ["cargo", "nextest", "run", "--no-fail-fast", "--retries"])
        self.assertIn("--cargo-metadata", run_call.args[0])
        self.assertIn("--binaries-metadata", run_call.args[0])
        self.assertEqual(run_call.args[1]["CARGO_BIN_EXE_mekugi-app-server"], str(output / "mekugi-app-server"))
        for call in calls[1:]:
            self.assertEqual(call.args[1].get("NEXTEST_PROFILE"), "local")

        filtered_calls, _, output = self.run_action(
            "test", "--test-filter", "websocket", target_env="other-target", nextest=True,
        )
        selection = [*list_prefix, str(output.parent / "codex-rs/other-target"), *packages]
        self.assertEqual(len(filtered_calls), 3)
        self.assertEqual(
            filtered_calls[1].args[0],
            [*selection, "--test", "subprocess", "--test", "all"],
        )
        self.assertNotIn("CARGO_BIN_EXE_mekugi-app-server", filtered_calls[1].args[1])
        self.assertIn("--cargo-metadata", filtered_calls[2].args[0])
        self.assertIn("--binaries-metadata", filtered_calls[2].args[0])
        self.assertEqual(filtered_calls[2].args[0][-1], "websocket")
        self.assertEqual(filtered_calls[2].args[1]["CARGO_BIN_EXE_mekugi-app-server"], str(output / "mekugi-app-server"))

    def test_runtime_and_filtered_libraries_batch_uses_nextest_when_available(self):
        calls, copies, _ = self.run_action(
            "test", "--lib-test", "runner-test=one", "--lib-test", "runner-test=two",
            "--integration-test", "runner-test:scenario=integration",
            nextest=True,
        )
        self.assertEqual(copies, 3)
        stage, = [call.args[0] for call in calls if call.args[0][1] == "build"]
        self.assertIn("core_test_support", stage)
        self.assertEqual(stage[stage.index("--features") + 1], "tokio/test-util")

        lists = [call for call in calls if call.args[0][1:3] == ["nextest", "list"]]
        self.assertCountEqual(
            [("--lib" in call.args[0], "--test" in call.args[0]) for call in lists],
            [(True, False), (False, True)],
        )
        metadata = {str(call.kwargs["stdout_path"]) for call in lists}
        for call in lists:
            self.assertIn("binaries-only", call.args[0])
            self.assertNotIn("CARGO_BIN_EXE_mekugi-app-server", call.args[1])

        expressions = []
        for call in calls:
            cmd, env = call.args
            if cmd[1:3] != ["nextest", "run"]:
                continue
            self.assertIn("CARGO_BIN_EXE_mekugi-app-server", env)
            self.assertIn("--cargo-metadata", cmd)
            self.assertIn(cmd[cmd.index("--binaries-metadata") + 1], metadata)
            self.assertIn("--no-tests=fail", cmd)
            expressions.append(cmd[cmd.index("-E") + 1])
        self.assertCountEqual(expressions, [
            f"(package(=runner-test) & test(~{name}))" for name in ("one", "two", "integration")
        ])

    def test_nextest_list_failure_surfaces_cargo_test_no_run_diagnostic(self):
        compile_args = [
            "--locked", "--cargo-profile", "dev-small",
            "--target-dir", "/tmp/target", "-p", "codex-core", "--lib",
        ]
        compile_env = {"RUST_MIN_STACK": "8388608"}
        runtime_env = {"CARGO_BIN_EXE_mekugi-app-server": "/tmp/mekugi-app-server"}
        extra_configs = ('profile.release.strip="symbols"',)
        list_err = subprocess.CalledProcessError(101, ["cargo", "nextest", "list"])
        diag_err = subprocess.CalledProcessError(101, ["cargo", "test", "--no-run"])

        for diag_side_effect in (diag_err, None):
            with self.subTest(diag_fails=diag_side_effect is not None):
                calls = []

                def fake_subprocess_run(args, **kwargs):
                    calls.append((args, kwargs))
                    if len(calls) == 1:
                        raise list_err
                    if diag_side_effect is not None:
                        raise diag_side_effect

                stderr = io.StringIO()
                with (
                    patch.object(build.subprocess, "run", side_effect=fake_subprocess_run),
                    patch.object(sys, "stderr", stderr),
                ):
                    with self.assertRaises(subprocess.CalledProcessError) as ctx:
                        build._run_nextest_with_runtime_env(
                            "{}",
                            compile_args,
                            [["--no-tests=fail", "-E", "package(=codex-core)"]],
                            compile_env,
                            runtime_env,
                            extra_configs=extra_configs,
                        )
                self.assertIs(ctx.exception, list_err)
                self.assertEqual(len(calls), 2)
                self.assertIn("--cargo-quiet", calls[0][0])
                self.assertEqual(
                    calls[1][0],
                    [
                        "cargo", "--config", extra_configs[0],
                        "test", "--no-run",
                        "--locked", "--profile", "dev-small",
                        "--target-dir", "/tmp/target", "-p", "codex-core", "--lib",
                    ],
                )
                self.assertNotIn("-q", calls[1][0])
                self.assertNotIn("CARGO_BIN_EXE_mekugi-app-server", calls[1][1]["env"])
                self.assertNotIn("stdout", calls[1][1])
                self.assertIn("cargo test --no-run", stderr.getvalue())

        self.assertEqual(
            build._nextest_compile_args_to_cargo_test(["--cargo-profile=dev-small", "-p", "codex-core"]),
            ["cargo", "test", "--no-run", "--profile=dev-small", "-p", "codex-core"],
        )

    def test_cargo_fallback_rejects_a_filter_matching_only_ignored_tests(self):
        with (
            patch.dict(os.environ, {"CARGO_PKG_NAME": "runner-test"}),
            patch.object(build.subprocess, "check_output", side_effect=[
                "live: test\nstale: test\n", "stale: test\n",
            ]),
            self.assertRaisesRegex(SystemExit, "no runnable tests matching 'stale'"),
        ):
            build.run_test_harness("scenario", '{"runner-test":["live","stale"]}', '{}')

    def test_explicit_profile_and_stack_override_defaults(self):
        calls, _, _ = self.run_action("test", "--profile", "release", "--", "-p", "codex-core", "--lib", stack="16777216")
        self.assertEqual(calls[0].args[0][4], "release")
        self.assertEqual(calls[0].args[1]["RUST_MIN_STACK"], "16777216")

    def test_local_build_and_release_packaging_lto(self):
        for arguments, lto_override, cgu_override, expected_lto_env, expected_lto_cfg, expected_cgu_cfg in [
            (("build", "--profile", ""), None, None, None, 'profile.release.lto="off"', "profile.release.codegen-units=16"),
            (("build", "--profile", ""), "thin", None, "thin", None, "profile.release.codegen-units=16"),
            (("build", "--profile", ""), None, "4", None, 'profile.release.lto="off"', None),
            (("build", "--profile", "release"), None, None, None, None, None),
            (("package", "--profile", ""), None, None, None, None, None),
        ]:
            with self.subTest(arguments=arguments, lto_override=lto_override, cgu_override=cgu_override):
                calls, copies, _ = self.run_action(
                    *arguments,
                    release_lto=lto_override,
                    release_codegen_units=cgu_override,
                )
                self.assertEqual(len(calls), 1)
                command, env = calls[0].args
                extra_configs = calls[0].kwargs.get("extra_configs", ())
                self.assertEqual(command[:5], ["cargo", "build", "--locked", "--profile", "release"])
                self.assertNotIn("exec-server", command)
                self.assertEqual(env.get("CARGO_PROFILE_RELEASE_LTO"), expected_lto_env)
                self.assertEqual(env.get("CARGO_PROFILE_RELEASE_CODEGEN_UNITS"), cgu_override)
                self.assertNotIn("CARGO_PROFILE_RELEASE_STRIP", env)
                self.assertIn('profile.release.strip="symbols"', extra_configs)
                self.assertEqual(
                    [cfg for cfg in extra_configs if cfg.startswith("profile.release.lto=")],
                    [expected_lto_cfg] if expected_lto_cfg else [],
                )
                if expected_cgu_cfg is not None:
                    self.assertIn(expected_cgu_cfg, extra_configs)
                else:
                    self.assertNotIn("profile.release.codegen-units=16", extra_configs)
                self.assertEqual(copies, 3)

    def test_staged_build_relinks_when_only_git_revision_changes(self):
        calls, _, _ = self.run_action("build", repeat_revision=b"another-revision")
        self.assertEqual(
            [call.args[1]["STABLE_GIT_COMMIT"] for call in calls],
            ["test-revision", "another-revision"],
        )

    def test_staged_build_reuse_tracks_lto_override(self):
        for second_lto, expected_builds in [("off", 1), ("false", 2), ("thin", 2)]:
            with self.subTest(second_lto=second_lto):
                calls, _, _ = self.run_action("build", release_lto="off", repeat_lto=second_lto)
                self.assertEqual(len(calls), expected_builds)

    def test_dev_small_does_not_leak_release_profile_env_vars(self):
        calls, _, _ = self.run_action("check", "--", "-p", "codex-core")
        self.assertEqual(len(calls), 1)
        _, env = calls[0].args
        self.assertNotIn("CARGO_PROFILE_RELEASE_STRIP", env)
        self.assertNotIn("CARGO_PROFILE_RELEASE_LTO", env)
        self.assertNotIn("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", env)
        self.assertEqual(calls[0].kwargs.get("extra_configs", []), [])

    def test_nextest_action_uses_dev_small_and_local_profile(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "codex-rs"
            rust.mkdir()
            (rust / "Cargo.toml").write_text('[package]\nname = "runner-test"\nversion = "0.1.0"\nedition = "2021"\n')
            (rust / "src").mkdir()
            (rust / "src/lib.rs").touch()
            (rust / "Cargo.lock").write_text('version = 4\n\n[[package]]\nname = "runner-test"\nversion = "0.1.0"\n')
            cargo_home = root / "cargo-home"
            cargo_home.mkdir()
            (cargo_home / "config.toml").write_text('[build]\ntarget-dir = "shared-target"\n')
            targets = ModuleType("codex_package.targets")
            targets.TARGET_SPECS = {"x86_64-unknown-linux-gnu": SimpleNamespace(is_linux=True)}
            v8 = ModuleType("codex_package.v8")
            cargo_bin = Path(build.subprocess.check_output(
                ["rustup", "which", "cargo"], cwd=build.RUST, text=True,
            ).strip()).parent
            env = {"PATH": str(cargo_bin) + os.pathsep + os.environ["PATH"], "CARGO_HOME": str(cargo_home)}
            check_output = build.subprocess.check_output
            def fake_co(cmd, **kw):
                if cmd[0] == "rustc":
                    return "host: x86_64-unknown-linux-gnu\n"
                return check_output(cmd, **kw)
            with (
                patch.object(build, "RUST", rust),
                patch.object(build, "CODEX", root),
                patch.object(sys, "argv", ["build.py", "nextest", "--locked", "-p", "codex-core"]),
                patch.object(sys, "path", sys.path.copy()),
                patch.dict(os.environ, env, clear=True),
                patch.dict(sys.modules, {"codex_package.targets": targets, "codex_package.v8": v8}),
                patch.object(build.subprocess, "check_output", side_effect=fake_co),
                patch.object(v8, "resolve_codex_v8_cargo_env", create=True, return_value={"RUSTY_V8_ARCHIVE": "pinned-v8"}),
                patch.object(build, "run") as run,
            ):
                build.main()
                self.assertEqual(len(run.call_args_list), 1)
                cmd, call_env = run.call_args_list[0].args
                self.assertEqual(cmd[:7], [
                    "cargo", "nextest", "run", "--no-fail-fast",
                    "--cargo-profile", "dev-small", "--target-dir",
                ])
                self.assertEqual(cmd[-3:], ["--locked", "-p", "codex-core"])
                self.assertEqual(call_env["NEXTEST_PROFILE"], "local")
                self.assertEqual(call_env["OPENSSL_STATIC"], "1")
                self.assertEqual(call_env["RUSTY_V8_ARCHIVE"], "pinned-v8")

    def test_nextest_no_run_omits_no_fail_fast(self):
        calls, _, _ = self.run_passthrough("nextest", "--no-run", "--locked", "-p", "codex-core")
        self.assertEqual(len(calls), 1)
        cmd, _ = calls[0].args
        self.assertEqual(cmd[:3], ["cargo", "nextest", "run"])
        self.assertNotIn("--no-fail-fast", cmd)
        self.assertIn("--no-run", cmd)

    def test_clippy_action_uses_dev_small_and_preserves_lint_flags(self):
        calls, target_dir, _ = self.run_passthrough("clippy", "--tests", "-p", "codex-core", "--", "-D", "warnings")
        self.assertEqual(len(calls), 1)
        cmd, call_env = calls[0].args
        self.assertEqual(cmd, [
            "cargo", "clippy", "--locked", "--profile", "dev-small",
            "--target-dir", str(target_dir), "--tests", "-p", "codex-core",
            "--", "-D", "warnings",
        ])
        self.assertEqual(call_env["OPENSSL_STATIC"], "1")
        self.assertEqual(call_env["RUSTY_V8_ARCHIVE"], "pinned-v8")
        self.assertNotIn("BASH_ENV", call_env)

    def test_clippy_action_defaults_to_tests_unless_target_selected(self):
        calls, target_dir, _ = self.run_passthrough("clippy", "-p", "codex-core", "--", "-D", "warnings")
        self.assertEqual(calls[0].args[0], [
            "cargo", "clippy", "--locked", "--profile", "dev-small",
            "--target-dir", str(target_dir), "--tests", "-p", "codex-core",
            "--", "-D", "warnings",
        ])

        calls, target_dir, _ = self.run_passthrough(
            "clippy", "--no-deps", "-p", "codex-core", "--lib", "--", "-D", "warnings"
        )
        self.assertEqual(calls[0].args[0], [
            "cargo", "clippy", "--locked", "--profile", "dev-small",
            "--target-dir", str(target_dir), "--no-deps", "-p", "codex-core", "--lib",
            "--", "-D", "warnings",
        ])

        calls, target_dir, _ = self.run_passthrough(
            "clippy", "-p", "codex-core", "--test=all", "--", "-D", "warnings"
        )
        self.assertEqual(calls[0].args[0], [
            "cargo", "clippy", "--locked", "--profile", "dev-small",
            "--target-dir", str(target_dir), "-p", "codex-core", "--test=all",
            "--", "-D", "warnings",
        ])

    def test_quiet_cargo_warns_when_profile_lock_is_held(self):
        if build.fcntl is None:
            self.skipTest("fcntl unavailable")
        with tempfile.TemporaryDirectory() as directory:
            target_dir = Path(directory)
            lock_path = target_dir / "dev-small" / ".cargo-lock"
            lock_path.parent.mkdir(parents=True)
            lock_path.write_bytes(b"")
            cmd = [
                "cargo", "clippy", "--locked", "--profile", "dev-small",
                "--target-dir", str(target_dir), "--", "-D", "warnings",
            ]
            with open(lock_path, "r+b") as held:
                build.fcntl.flock(held.fileno(), build.fcntl.LOCK_EX | build.fcntl.LOCK_NB)
                stderr = io.StringIO()
                with (
                    patch.object(build.subprocess, "run"),
                    patch.object(build.sys, "stderr", stderr),
                ):
                    build.run(cmd, {})
                self.assertIn(f"waiting for Cargo lock on {lock_path}", stderr.getvalue())

            stderr = io.StringIO()
            with (
                patch.object(build.subprocess, "run"),
                patch.object(build.sys, "stderr", stderr),
            ):
                build.run(cmd, {})
            self.assertEqual(stderr.getvalue(), "")

    def test_staging_identity_excludes_build_py_and_tracks_build_configs(self):
        self.assertNotIn("runtime/build.py", build.STAGED_IDENTITY_ROOTS)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "out"
            output.mkdir()
            with (
                patch.object(build, "CODEX", root),
                patch.object(build.subprocess, "check_output", return_value=b""),
            ):
                id_a = build.staging_identity("release", "x86_64-unknown-linux-gnu", output, {"b", "a"})
                id_b = build.staging_identity(
                    "release", "x86_64-unknown-linux-gnu", output, {"a", "b"},
                    build_configs=("profile.release.lto=false",),
                )
                self.assertNotEqual(id_a, id_b)

    def run_passthrough(self, action, *arguments):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "codex-rs"
            rust.mkdir()
            (rust / "Cargo.toml").write_text('[package]\nname = "runner-test"\nversion = "0.1.0"\nedition = "2021"\n')
            (rust / "src").mkdir()
            (rust / "src/lib.rs").touch()
            (rust / "Cargo.lock").write_text('version = 4\n\n[[package]]\nname = "runner-test"\nversion = "0.1.0"\n')
            cargo_home = root / "cargo-home"
            cargo_home.mkdir()
            (cargo_home / "config.toml").write_text('[build]\ntarget-dir = "shared-target"\n')
            targets = ModuleType("codex_package.targets")
            targets.TARGET_SPECS = {"x86_64-unknown-linux-gnu": SimpleNamespace(is_linux=True)}
            v8 = ModuleType("codex_package.v8")
            cargo_bin = Path(build.subprocess.check_output(
                ["rustup", "which", "cargo"], cwd=build.RUST, text=True,
            ).strip()).parent
            env = {
                "PATH": str(cargo_bin) + os.pathsep + os.environ["PATH"],
                "CARGO_HOME": str(cargo_home),
                "BASH_ENV": "hook",
            }
            check_output = build.subprocess.check_output
            def fake_co(cmd, **kw):
                if cmd[0] == "rustc":
                    return "host: x86_64-unknown-linux-gnu\n"
                return check_output(cmd, **kw)
            with (
                patch.object(build, "RUST", rust),
                patch.object(build, "CODEX", root),
                patch.object(sys, "argv", ["build.py", action, *arguments]),
                patch.object(sys, "path", sys.path.copy()),
                patch.dict(os.environ, env, clear=True),
                patch.dict(sys.modules, {"codex_package.targets": targets, "codex_package.v8": v8}),
                patch.object(build.subprocess, "check_output", side_effect=fake_co),
                patch.object(v8, "resolve_codex_v8_cargo_env", create=True, return_value={"RUSTY_V8_ARCHIVE": "pinned-v8"}),
                patch.object(build, "run") as run,
            ):
                build.main()
                return run.call_args_list, root / "shared-target", root

    def test_cargo_target_directory_configuration(self):
        for config, environment in [
            ("shared-target", None),
            ("/configured-target", None),
            ("shared-target", "relative-override"),
            ("shared-target", "/environment-target"),
            (None, None),
        ]:
            with self.subTest(config=config, environment=environment):
                self.run_action("build", target_config=config, target_env=environment)

    def test_disk_space_precheck_fails_fast_and_honors_override(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target_dir = root / "targets" / "nested-worktree"
            low_usage = SimpleNamespace(
                total=100 * 1024**3, used=99 * 1024**3, free=512 * 1024**2
            )
            ok_usage = SimpleNamespace(
                total=100 * 1024**3, used=20 * 1024**3, free=80 * 1024**3
            )
            with patch.object(build.shutil, "disk_usage", return_value=low_usage):
                with self.assertRaisesRegex(
                    RuntimeError,
                    r"insufficient free disk space for native test.*512 MiB free, need at least 4096 MiB",
                ):
                    build._check_free_disk_space(
                        (target_dir,), action="test", env={}, target_dir=target_dir
                    )
                build._check_free_disk_space(
                    (target_dir,),
                    action="test",
                    env={"MEKUGI_MIN_FREE_DISK_MIB": "0"},
                    target_dir=target_dir,
                )
                build._check_free_disk_space(
                    (target_dir,),
                    action="test",
                    env={"MEKUGI_MIN_FREE_DISK_MIB": "256"},
                    target_dir=target_dir,
                )
            with patch.object(build.shutil, "disk_usage", return_value=ok_usage):
                build._check_free_disk_space(
                    (target_dir,), action="build", env={}, target_dir=target_dir
                )
            for bad in ("-1", "abc"):
                with self.assertRaisesRegex(RuntimeError, r"invalid MEKUGI_MIN_FREE_DISK_MIB"):
                    build._check_free_disk_space(
                        (target_dir,),
                        action="check",
                        env={"MEKUGI_MIN_FREE_DISK_MIB": bad},
                        target_dir=target_dir,
                    )

    def test_main_fails_fast_on_low_disk_before_cargo(self):
        low_usage = SimpleNamespace(total=100 * 1024**3, used=99 * 1024**3, free=100 * 1024**2)
        with patch.object(build.shutil, "disk_usage", return_value=low_usage):
            with self.assertRaisesRegex(RuntimeError, r"insufficient free disk space for native check"):
                self.run_action("check")


    def test_codex_core_features_match_across_selector_groups(self):
        def resolved_features(args, *, no_dev=False):
            edges = "no-build,no-dev,no-proc-macro" if no_dev else "no-build,no-proc-macro"
            out = subprocess.check_output(
                ["cargo", "tree", "--locked", "--prefix", "none", "-e", edges, "-f", "{p}\t{f}", *args],
                cwd=build.RUST,
                text=True,
            )
            features_by_pkg = {}
            for line in out.splitlines():
                line = line.replace(" (*)", "").rstrip()
                if not line:
                    continue
                pkg, _, raw_feats = line.partition("\t")
                feats = ",".join(sorted(f for f in raw_feats.split(",") if f))
                features_by_pkg.setdefault(pkg.strip(), set()).add(feats)
            return {pkg: sorted(feats) for pkg, feats in features_by_pkg.items()}

        core_deps = set(resolved_features(["-p", "codex-core"], no_dev=True))
        groups = {
            "staging_batches": (
                [
                    "-p", "codex-app-server",
                    "-p", "codex-code-mode-host",
                    "-p", "codex-rmcp-client",
                    "-p", "core_test_support",
                    "--features", "tokio/test-util",
                ],
                True,
            ),
            "batch_app_core": (["-p", "codex-app-server", "-p", "codex-core"], False),
            "batch_core_only": (["-p", "codex-core"], False),
            "default_fork_libs": (
                [
                    *(arg for pkg in build.FORK_LIB_PACKAGES for arg in ("-p", pkg)),
                    "-p", "codex-core",
                ],
                False,
            ),
            "default_suite": (
                [
                    "-p", "codex-app-server",
                    "-p", "codex-code-mode-host",
                    "-p", "codex-app-server-subprocess-tests",
                ],
                False,
            ),
        }
        resolved = {
            name: {
                pkg: feats
                for pkg, feats in resolved_features(args, no_dev=no_dev).items()
                if pkg in core_deps
            }
            for name, (args, no_dev) in groups.items()
        }
        baseline = resolved["batch_app_core"]
        for name, current in resolved.items():
            if name == "batch_app_core":
                continue
            diffs = {
                pkg: (baseline.get(pkg), current.get(pkg))
                for pkg in sorted(core_deps)
                if baseline.get(pkg) != current.get(pkg)
            }
            self.assertEqual(
                diffs,
                {},
                f"codex-core dependency feature drift between batch_app_core and {name}: {diffs}",
            )


if __name__ == "__main__":
    unittest.main()
