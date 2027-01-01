#!/usr/bin/env python3
"""Check, build, test and package the native runtime without installing it."""

import argparse
try:
    import fcntl
except ImportError:
    fcntl = None
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile


CODEX = Path(__file__).resolve().parent.parent
RUST = CODEX / "codex-rs"
STAGED_IDENTITY_FILE = ".staged-identity"
STAGED_IDENTITY_ROOTS = (".cargo", "codex-rs", "internal/gemini", "scripts/codex_package", "third_party/v8")
FORK_LIB_PACKAGES = ("codex-models-manager", "codex-features", "codex-prompts")
CORE_LIB_TEST_FILTERS = ("context_sources::tests", "mekugi_guidance::tests")
# Own test target so the runtime selection does not compile the whole `all` suite.
CORE_GUIDANCE_TEST = "first_request_guidance"
_MIN_FREE_DISK_MIB_ENV = "MEKUGI_MIN_FREE_DISK_MIB"
_DEFAULT_MIN_FREE_DISK_MIB = {
    "build": 4096,
    "test": 4096,
    "package": 4096,
    "check": 2048,
    "clippy": 2048,
    "nextest": 2048,
}

_ANSI_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
_NEXTEST_RULE_RE = re.compile(r"^─{4,}$")
_NEXTEST_STARTING_RE = re.compile(r"^\s+Starting \d+ tests? across \d+ binar")
_NEXTEST_SUMMARY_RE = re.compile(r"^\s+Summary \[")
_NEXTEST_FAILURE_RE = re.compile(
    r"^\s+(?:FAIL|TIMEOUT|LEAK|EXECFAIL) \[|^\s+(?:stdout|stderr) ─|^  Cancelling "
)
_NEXTEST_OUTPUT_FLAGS = frozenset({
    "-v", "--verbose", "--cargo-verbose", "--no-capture", "--nocapture",
    "--status-level", "--final-status-level", "--show-progress",
    "--success-output", "--failure-output", "--list", "-h", "--help",
})
_NEXTEST_OUTPUT_ENV = (
    "NEXTEST_STATUS_LEVEL",
    "NEXTEST_FINAL_STATUS_LEVEL",
    "NEXTEST_SHOW_PROGRESS",
    "NEXTEST_SUCCESS_OUTPUT",
    "NEXTEST_VERBOSE",
)
_CARGO_VERBOSE_FLAGS = frozenset({"-v", "-vv", "--verbose", "--message-format", "-h", "--help"})
_CARGO_QUIET_FLAGS = frozenset({"-q", "--quiet"})
_CARGO_TARGET_FLAGS = frozenset({
    "--lib", "--bins", "--bin", "--examples", "--example",
    "--tests", "--test", "--benches", "--bench", "--all-targets",
})
_HARNESS_RAW_FLAGS = frozenset({"--nocapture", "--show-output", "--list", "--format", "-h", "--help"})
_CARGO_TEST_RUNNING_RE = re.compile(r"^running (\d+) tests?$")
_CARGO_TEST_DOTS_RE = re.compile(r"^[.i]+(?: \d+/\d+)?$")
_CARGO_TEST_RESULT_OK_RE = re.compile(
    r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([0-9.]+)s$"
)
_CARGO_TEST_FAIL_START_RE = re.compile(r"^(?:failures:|.+ --- FAILED|test result: FAILED\.)")


def _release_configs(action: str, profile: str, explicit_profile: str | None, env) -> list[str]:
    configs = []
    if profile == "release":
        if "CARGO_PROFILE_RELEASE_STRIP" not in env:
            configs.append('profile.release.strip="symbols"')
        if action == "build" and not explicit_profile:
            if "CARGO_PROFILE_RELEASE_LTO" not in env:
                # Cargo's false still enables ThinLTO within each crate.
                configs.append('profile.release.lto="off"')
            if "CARGO_PROFILE_RELEASE_CODEGEN_UNITS" not in env:
                configs.append("profile.release.codegen-units=16")
    return configs


def staging_identity(
    profile: str,
    target: str,
    output: Path,
    staged_names: set[str],
    *,
    build_configs: tuple[str, ...] = (),
) -> str:
    excluded = {(output / name).resolve() for name in staged_names | {STAGED_IDENTITY_FILE}}
    digest = hashlib.sha256()
    digest.update(f"{profile}\0{target}\0".encode())
    for name in sorted(staged_names):
        digest.update(f"staged:{name}\0".encode())
    for cfg in build_configs:
        digest.update(f"cfg:{cfg}\0".encode())
    digest.update(
        subprocess.check_output(
            ["git", "ls-tree", "-rz", "HEAD", "--", *STAGED_IDENTITY_ROOTS], cwd=CODEX
        )
    )
    digest.update(b"\0diff\0")
    digest.update(
        subprocess.check_output(
            ["git", "diff", "--binary", "HEAD", "--", *STAGED_IDENTITY_ROOTS], cwd=CODEX
        )
    )
    untracked = subprocess.check_output(
        [
            "git", "ls-files", "--others", "--exclude-standard", "-z", "--",
            *STAGED_IDENTITY_ROOTS,
        ],
        cwd=CODEX,
    ).split(b"\0")[:-1]
    digest.update(b"\0untracked\0")
    for rel in sorted(untracked):
        path = CODEX / rel.decode("utf-8", errors="surrogateescape")
        if path.resolve() in excluded:
            continue
        digest.update(rel + b"\0")
        if path.is_file():
            digest.update(path.read_bytes())
    return digest.hexdigest()


def _nextest_substring(pattern: str) -> str:
    escaped = pattern.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
    return f"test(~{escaped})"


def _has_flag(args, flags) -> bool:
    return any(arg in flags or arg.split("=", 1)[0] in flags for arg in args)


def _flag_value(args, flags) -> str | None:
    for idx, arg in enumerate(args):
        name, sep, value = arg.partition("=")
        if sep and name in flags:
            return value
        if arg in flags and idx + 1 < len(args):
            return args[idx + 1]
    return None


def _warn_if_cargo_locked(args) -> None:
    if fcntl is None:
        return
    separator = args.index("--") if "--" in args else len(args)
    cargo_args = args[:separator]
    target_dir = _flag_value(cargo_args, {"--target-dir"})
    if not target_dir:
        return
    profile = _flag_value(cargo_args, {"--profile", "--cargo-profile"})
    if profile is None and "--release" in cargo_args:
        profile = "release"
    profile_dir = "debug" if profile in (None, "dev") else profile
    lock_path = Path(target_dir) / profile_dir / ".cargo-lock"
    if not lock_path.is_file():
        return
    try:
        with open(lock_path, "rb") as handle:
            fcntl.flock(handle.fileno(), fcntl.LOCK_SH | fcntl.LOCK_NB)
            fcntl.flock(handle.fileno(), fcntl.LOCK_UN)
    except BlockingIOError:
        sys.stderr.write(f"note: waiting for Cargo lock on {lock_path} (another build is running)\n")
        sys.stderr.flush()
    except OSError:
        return


def _existing_ancestor(path: Path) -> Path:
    cur = path
    while not cur.exists():
        parent = cur.parent
        if parent == cur:
            return cur
        cur = parent
    return cur


def _check_free_disk_space(
    paths: tuple[Path, ...], *, action: str, env, target_dir: Path | None = None
) -> None:
    raw = env.get(_MIN_FREE_DISK_MIB_ENV)
    if raw is None or raw == "":
        min_mib = _DEFAULT_MIN_FREE_DISK_MIB.get(action, 2048)
    else:
        try:
            min_mib = int(raw)
        except ValueError as exc:
            raise RuntimeError(
                f"invalid {_MIN_FREE_DISK_MIB_ENV} value {raw!r}: expected non-negative integer MiB"
            ) from exc
        if min_mib < 0:
            raise RuntimeError(
                f"invalid {_MIN_FREE_DISK_MIB_ENV} value {raw!r}: expected non-negative integer MiB"
            )
    if min_mib == 0:
        return
    seen_devs: set[int] = set()
    for path in paths:
        probe = _existing_ancestor(path)
        try:
            dev = probe.stat().st_dev
            if dev in seen_devs:
                continue
            seen_devs.add(dev)
            free_mib = shutil.disk_usage(probe).free // (1024 * 1024)
        except OSError:
            continue
        if free_mib < min_mib:
            hint = f", or prune stale Rust caches under {target_dir.parent}" if target_dir is not None else ""
            raise RuntimeError(
                f"insufficient free disk space for native {action} on {probe}: "
                f"{free_mib} MiB free, need at least {min_mib} MiB "
                f"(set {_MIN_FREE_DISK_MIB_ENV}=0 to bypass{hint})"
            )


def is_compact(env) -> bool:
    """Compact test and build noise locally unless raw output is requested."""
    rtk = env.get("RTK")
    if rtk is not None:
        return rtk != ""
    return not env.get("CI")


def _run_compact_nextest(args, env):
    in_failure = False
    seen_starting = False
    emitted = False
    buffered = []
    with subprocess.Popen(
        args, cwd=RUST, env=env, stderr=subprocess.PIPE, text=True, errors="replace"
    ) as process:
        assert process.stderr is not None
        for line in process.stderr:
            if in_failure:
                sys.stderr.write(line)
                sys.stderr.flush()
                emitted = True
                continue
            plain = _ANSI_RE.sub("", line)
            stripped = plain.rstrip("\r\n")
            if _NEXTEST_FAILURE_RE.match(plain):
                in_failure = True
                sys.stderr.write(line)
                sys.stderr.flush()
                emitted = True
            elif _NEXTEST_RULE_RE.match(stripped) or plain.startswith(" Nextest run ID "):
                buffered.append(line)
            elif not seen_starting and _NEXTEST_STARTING_RE.match(plain):
                seen_starting = True
                buffered.append(line)
            elif _NEXTEST_SUMMARY_RE.match(plain):
                sys.stderr.write(line.lstrip())
                sys.stderr.flush()
                emitted = True
            else:
                sys.stderr.write(line)
                sys.stderr.flush()
                emitted = True
        rc = process.wait()
    if rc != 0:
        if not emitted and buffered:
            sys.stderr.writelines(buffered)
            sys.stderr.flush()
        raise subprocess.CalledProcessError(rc, args)


def _run_compact_cargo_test(args, env):
    in_failure = False
    emitted = False
    buffered = []
    suites = 0
    passed = 0
    ignored = 0
    filtered = 0
    elapsed = 0.0
    with subprocess.Popen(
        args, cwd=RUST, env=env, stdout=subprocess.PIPE, text=True, errors="replace"
    ) as process:
        assert process.stdout is not None
        for line in process.stdout:
            if in_failure:
                sys.stdout.write(line)
                sys.stdout.flush()
                emitted = True
                continue
            plain = _ANSI_RE.sub("", line)
            stripped = plain.rstrip("\r\n")
            if _CARGO_TEST_FAIL_START_RE.match(stripped):
                in_failure = True
                sys.stdout.write(line)
                sys.stdout.flush()
                emitted = True
            elif stripped == "" or _CARGO_TEST_RUNNING_RE.match(stripped) or _CARGO_TEST_DOTS_RE.match(stripped):
                buffered.append(line)
            elif match := _CARGO_TEST_RESULT_OK_RE.match(stripped):
                buffered.append(line)
                suites += 1
                passed += int(match.group(1))
                ignored += int(match.group(2))
                filtered += int(match.group(4))
                elapsed += float(match.group(5))
            else:
                sys.stdout.write(line)
                sys.stdout.flush()
                emitted = True
        rc = process.wait()
    if rc != 0:
        if not emitted and buffered:
            sys.stdout.writelines(buffered)
            sys.stdout.flush()
        raise subprocess.CalledProcessError(rc, args)
    if suites > 0 and not in_failure:
        parts = [f"{passed} passed"]
        if ignored:
            parts.append(f"{ignored} ignored")
        if filtered:
            parts.append(f"{filtered} filtered out")
        sys.stdout.write(f"Rust tests: {', '.join(parts)} [{elapsed:.2f}s]\n")
        sys.stdout.flush()


def run(args, env, *, runner_config=None, extra_configs=(), stdout_path=None, compact=None):
    args = list(args)
    env = dict(env)
    separator = args.index("--") if "--" in args else len(args)
    options = []
    global_options = ["--config", runner_config] if runner_config else []
    for cfg in extra_configs:
        global_options.extend(["--config", cfg])
    # sccache hashes CARGO_* variables, even when their values merely restate
    # Cargo configuration. Pass these overrides as options instead.
    target_dir = env.pop("CARGO_TARGET_DIR", None)
    reuses_nextest_build = args[:2] == ["cargo", "nextest"] and _has_flag(
        args[:separator], {"--binaries-metadata", "--archive-file"}
    )
    if (
        target_dir is not None
        and not reuses_nextest_build
        and not _has_flag(args[:separator], {"--target-dir"})
    ):
        options.extend(["--target-dir", target_dir])
    incremental = env.get("CARGO_INCREMENTAL")
    if incremental in {"0", "1"}:
        env.pop("CARGO_INCREMENTAL")
        # This environment override wins over config, including caller --config.
        # Keep configs on the same side of the subcommand. A config after
        # it can shadow the host cargo launcher's leading --config options.
        has_local_config = any(arg == "--config" or arg.startswith("--config=") for arg in args[2:separator])
        config_options = options if has_local_config or args[1] == "nextest" else global_options
        config_options.extend(["--config", f"build.incremental={'true' if incremental == '1' else 'false'}"])
    for env_key, cfg_key, bool_map in (
        ("CARGO_PROFILE_RELEASE_STRIP", "profile.release.strip", None),
        ("CARGO_PROFILE_RELEASE_LTO", "profile.release.lto", {"false": "false", "true": "true"}),
        ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "profile.release.codegen-units", "int"),
    ):
        val = env.pop(env_key, None)
        if val is not None:
            if bool_map == "int":
                rendered = val if val.isdigit() else json.dumps(val)
            else:
                rendered = bool_map[val] if bool_map and val in bool_map else json.dumps(val)
            has_local_config = any(arg == "--config" or arg.startswith("--config=") for arg in args[2:separator])
            config_options = options if has_local_config or args[1] == "nextest" else global_options
            config_options.extend(["--config", f"{cfg_key}={rendered}"])
    compact_mode = None
    compact_enabled = is_compact(env) if compact is None else compact
    if compact_enabled and args[:1] == ["cargo"]:
        if args[:3] == ["cargo", "nextest", "run"]:
            sub_opts = args[3:separator]
            if "--no-run" in sub_opts:
                if not _has_flag(sub_opts, {"--cargo-quiet", "--cargo-verbose", "-v", "--verbose", "-h", "--help"}):
                    options.append("--cargo-quiet")
            elif not _has_flag(sub_opts, _NEXTEST_OUTPUT_FLAGS) and not any(
                env.get(key) for key in _NEXTEST_OUTPUT_ENV
            ):
                if not reuses_nextest_build and not _has_flag(sub_opts, {"--cargo-quiet"}):
                    options.append("--cargo-quiet")
                options.extend([
                    "--status-level", "fail",
                    "--final-status-level", "fail",
                    "--show-progress=none",
                ])
                compact_mode = "nextest"
        elif args[:3] == ["cargo", "nextest", "list"]:
            sub_opts = args[3:separator]
            if not _has_flag(sub_opts, {"--cargo-quiet", "--cargo-verbose", "-v", "--verbose", "-h", "--help"}):
                options.append("--cargo-quiet")
        elif args[:2] == ["cargo", "test"] and runner_config is None:
            cargo_opts = args[2:separator]
            harness_opts = args[separator + 1:]
            if "--no-run" in cargo_opts:
                if not _has_flag(cargo_opts, _CARGO_VERBOSE_FLAGS | _CARGO_QUIET_FLAGS):
                    options.append("-q")
            elif not _has_flag(cargo_opts, _CARGO_VERBOSE_FLAGS) and not _has_flag(harness_opts, _HARNESS_RAW_FLAGS):
                if not _has_flag(cargo_opts, _CARGO_QUIET_FLAGS) and not _has_flag(harness_opts, _CARGO_QUIET_FLAGS):
                    options.append("-q")
                compact_mode = "cargo_test"
        elif args[:2] in (["cargo", "check"], ["cargo", "build"], ["cargo", "clippy"]):
            cargo_opts = args[2:separator]
            if not _has_flag(cargo_opts, _CARGO_VERBOSE_FLAGS | _CARGO_QUIET_FLAGS):
                options.append("-q")
    args[separator:separator] = options
    args[1:1] = global_options
    if "-q" in options or "--cargo-quiet" in options:
        _warn_if_cargo_locked(args)
    if stdout_path is not None:
        with open(stdout_path, "wb") as handle:
            subprocess.run(args, cwd=RUST, env=env, stdout=handle, check=True)
    elif compact_mode == "nextest":
        _run_compact_nextest(args, env)
    elif compact_mode == "cargo_test":
        _run_compact_cargo_test(args, env)
    else:
        subprocess.run(args, cwd=RUST, env=env, check=True)


def _nextest_compile_args_to_cargo_test(compile_args) -> list[str]:
    cargo_args = ["cargo", "test", "--no-run"]
    for arg in compile_args:
        if arg == "--cargo-profile":
            cargo_args.append("--profile")
        elif arg.startswith("--cargo-profile="):
            cargo_args.append("--profile=" + arg.split("=", 1)[1])
        else:
            cargo_args.append(arg)
    return cargo_args


def _run_nextest_with_runtime_env(
    metadata_raw: str,
    compile_args,
    run_batches,
    compile_env,
    runtime_env,
    *,
    extra_configs=(),
):
    with tempfile.TemporaryDirectory(prefix="mekugi-nextest-") as tmp:
        tmp_dir = Path(tmp)
        meta_path = tmp_dir / "cargo-metadata.json"
        bins_path = tmp_dir / "binaries-metadata.json"
        meta_path.write_text(metadata_raw, encoding="utf-8")
        try:
            run(
                [
                    "cargo", "nextest", "list",
                    "--list-type", "binaries-only",
                    "--message-format", "json",
                    *compile_args,
                ],
                compile_env,
                extra_configs=extra_configs,
                stdout_path=bins_path,
            )
        except subprocess.CalledProcessError:
            sys.stderr.write(
                "cargo nextest list failed; rerunning cargo test --no-run to surface compiler diagnostics:\n"
            )
            sys.stderr.flush()
            try:
                run(
                    _nextest_compile_args_to_cargo_test(compile_args),
                    compile_env,
                    extra_configs=extra_configs,
                    compact=False,
                )
            except subprocess.CalledProcessError:
                pass
            raise
        for run_args in run_batches:
            run(
                [
                    "cargo", "nextest", "run",
                    "--no-fail-fast", "--retries", "0",
                    "--cargo-metadata", str(meta_path),
                    "--binaries-metadata", str(bins_path),
                    *run_args,
                ],
                compile_env | runtime_env,
                extra_configs=extra_configs,
            )


def _bundle_gemini(output: Path) -> None:
    subprocess.run(
        [
            "bun", "build", "internal/gemini/runner.ts", "--target", "bun",
            "--outfile", str(output / "gemini-web.ts"),
        ],
        cwd=CODEX, check=True, stdout=subprocess.DEVNULL,
    )


def _stage_binaries(source: Path, output: Path, binaries: list[tuple[str, str]]) -> None:
    # Copy both before publishing. Replacing each file works even when the
    # previous executable is read-only or running.
    with tempfile.TemporaryDirectory(dir=output) as directory:
        stage = Path(directory)
        _bundle_gemini(stage)
        for _, binary in binaries:
            shutil.copy2(source / binary, stage / binary)
        for asset in stage.iterdir():
            asset.replace(output / asset.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "build", "test", "package", "nextest", "clippy"))
    parser.add_argument("--profile", help="default: dev-small for check/test, release without LTO for build, release for package")
    parser.add_argument("--output", type=Path, default=CODEX / "bin/native")
    parser.add_argument("--archive", type=Path, default=CODEX / "bin/mekugi-native.tar.gz")
    parser.add_argument("--test-filter", help="run matching app-server integration tests against the staged runtime")
    for kind, selector in (("lib", "PACKAGE"), ("bin", "PACKAGE:BINARY"), ("integration", "PACKAGE:TEST")):
        parser.add_argument(
            f"--{kind}-test", action="append", default=[], metavar=f"{selector}[=FILTER]",
            help=f"stage the runtime and run the selected {kind} tests; repeat to add selections",
        )
    parser.add_argument(
        "--reuse-staged",
        action="store_true",
        help="package binaries already staged in --output without invoking Cargo again",
    )
    argv = sys.argv[1:]
    if argv[:1] in (["nextest"], ["clippy"]):
        passthrough_args = argv[1:]
        args = argparse.Namespace(
            action=argv[0],
            profile=None,
            output=CODEX / "bin/native",
            archive=CODEX / "bin/mekugi-native.tar.gz",
            test_filter=None,
            lib_test=[],
            bin_test=[],
            integration_test=[],
            reuse_staged=False,
        )
        cargo_args = []
        separator = len(argv)
    else:
        passthrough_args = []
        separator = argv.index("--") if "--" in argv else len(argv)
        cargo_args = argv[separator + 1:]
        args = parser.parse_args(argv[:separator])
    if cargo_args and args.action not in {"check", "test"}:
        parser.error("Cargo selectors after -- are supported only by check and test")
    if args.test_filter is not None and (
        args.action != "test" or cargo_args or not args.test_filter or args.test_filter.startswith("-")
    ):
        parser.error("--test-filter requires a test name or substring for test without Cargo selectors")
    batches = {}
    for kind, selections in (("lib", args.lib_test), ("bin", args.bin_test), ("test", args.integration_test)):
        for selection in selections:
            target_spec, _, pattern = selection.partition("=")
            package, colon, name = target_spec.partition(":")
            if not package or (kind == "lib" and colon) or (kind != "lib" and not name):
                parser.error(f"invalid test selection: {selection!r}")
            batches.setdefault((kind, name), {}).setdefault(package, []).append(pattern)
    if batches and (args.action != "test" or args.test_filter is not None or separator < len(argv)):
        parser.error("batch selections require test without --test-filter or trailing Cargo selectors")
    if args.reuse_staged and args.action != "package":
        parser.error("--reuse-staged is supported only by package")
    profile = args.profile or ("dev-small" if args.action in {"check", "test", "nextest", "clippy"} else "release")

    os.environ["CODEX_REPO_ROOT"] = str(CODEX)
    sys.path.insert(0, str(CODEX / "scripts"))
    from codex_package.targets import TARGET_SPECS
    from codex_package.v8 import resolve_codex_v8_cargo_env

    version = subprocess.check_output(["rustc", "-vV"], cwd=RUST, text=True)
    target = next(line.removeprefix("host: ") for line in version.splitlines() if line.startswith("host: "))
    if target not in {"x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin"}:
        parser.error(f"unsupported native package host: {target}")
    spec = TARGET_SPECS[target]
    binaries = [("codex-app-server", "mekugi-app-server"), ("codex-code-mode-host", "codex-code-mode-host")]
    output = args.output.resolve()
    staged_names = {*(binary for _, binary in binaries), "mekugi-models.json", "gemini-web.ts"}
    env = dict(os.environ)
    release_configs = _release_configs(args.action, profile, args.profile, env)
    # run() forwards explicit LTO separately. Include it in both stamp paths.
    staged_configs = tuple(release_configs)
    if profile == "release" and "CARGO_PROFILE_RELEASE_LTO" in env:
        staged_configs += ("CARGO_PROFILE_RELEASE_LTO=" + env["CARGO_PROFILE_RELEASE_LTO"],)
    if args.action in {"build", "package"} or (args.action == "test" and not cargo_args):
        try:
            revision = subprocess.check_output(
                ["git", "describe", "--always", "--dirty", "--abbrev=40", "--exclude=*"], cwd=CODEX
            ).decode().strip()
        except (OSError, subprocess.CalledProcessError):
            if args.action == "package":
                raise
            revision = "dev"
        env["STABLE_GIT_COMMIT"] = revision
        staged_configs += ("STABLE_GIT_COMMIT=" + revision,)
    if args.reuse_staged:
        required = sorted(staged_names)
        missing = [name for name in required if not (output / name).is_file() or (output / name).stat().st_size == 0]
        if missing:
            raise RuntimeError(
                f"cannot reuse staged native runtime in {output}: missing {', '.join(missing)}"
            )
        stamp_path = output / STAGED_IDENTITY_FILE
        expected_identity = staging_identity(
            profile, target, output, staged_names, build_configs=staged_configs
        )
        actual_identity = stamp_path.read_text().strip() if stamp_path.is_file() else ""
        if actual_identity != expected_identity:
            raise RuntimeError(
                f"cannot reuse staged native runtime in {output}: staged identity does not match current checkout/profile"
            )
        package_archive(args.archive.resolve(), output, binaries, spec.is_linux, revision)
        return
    metadata_raw = subprocess.check_output(
        ["cargo", "metadata", "-q", "--locked", "--no-deps", "--format-version", "1"],
        cwd=RUST, env=env, text=True,
    )
    metadata = json.loads(metadata_raw)
    if batches:
        targets = {}
        library_kinds = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}
        for package in metadata["packages"]:
            available = set()
            for target_info in package["targets"]:
                if library_kinds.intersection(target_info["kind"]):
                    available.add(("lib", ""))
                for kind in target_info["kind"]:
                    available.add((kind, target_info["name"]))
            targets[package["name"]] = available
        for selector, filters in batches.items():
            for package in filters:
                if selector not in targets.get(package, ()):
                    parser.error(f"no {selector[0]} target {selector[1]!r} in package {package!r}")
    target_dir = Path(metadata["target_directory"])
    disk_paths = (target_dir, output)
    if args.action == "package":
        disk_paths = (*disk_paths, args.archive.resolve().parent)
    _check_free_disk_space(disk_paths, action=args.action, env=env, target_dir=target_dir)
    # Cargo's test loader can find a host-local shared OpenSSL that an extracted
    # package cannot. Link its static archives into both runtime executables.
    env["OPENSSL_STATIC"] = "1"
    if env.get("CODEX_V8_CACHE_ROOT"):
        v8_cache_root = Path(env["CODEX_V8_CACHE_ROOT"])
    elif target_dir.parent.name == "targets":
        # Share downloaded V8 archives across per-worktree target directories.
        v8_cache_root = target_dir.parent / "v8-artifacts"
    else:
        v8_cache_root = target_dir / "v8-artifacts"
    env.update(resolve_codex_v8_cargo_env(spec, cache_root=v8_cache_root))
    if args.action in {"check", "test", "nextest", "clippy"}:
        env.pop("BASH_ENV", None)
        # Match the fork's test runner: large async test futures need this stack.
        env.setdefault("RUST_MIN_STACK", "8388608")
        if not env.get("CI"):
            env.setdefault("NEXTEST_PROFILE", "local")
    if args.action == "nextest":
        nextest_sep = passthrough_args.index("--") if "--" in passthrough_args else len(passthrough_args)
        nextest_opts = passthrough_args[:nextest_sep]
        cmd = ["cargo", "nextest", "run"]
        if not _has_flag(nextest_opts, {"--no-run", "--fail-fast", "--no-fail-fast"}):
            cmd.append("--no-fail-fast")
        if not _has_flag(nextest_opts, {"--cargo-profile"}):
            cmd.extend(["--cargo-profile", profile])
        if not _has_flag(nextest_opts, {"--target-dir"}):
            cmd.extend(["--target-dir", str(target_dir)])
        cmd.extend(passthrough_args)
        run(cmd, env)
        return
    if args.action == "clippy":
        clippy_sep = passthrough_args.index("--") if "--" in passthrough_args else len(passthrough_args)
        clippy_opts = passthrough_args[:clippy_sep]
        clippy_tail = passthrough_args[clippy_sep:]
        # Pass --profile and --target-dir explicitly because cargo-clippy spawns
        # rustup's cargo directly, bypassing ~/.local/bin/cargo's target-dir wrapper.
        cmd = ["cargo", "clippy"]
        if not _has_flag(clippy_opts, {"--locked", "--offline", "--frozen"}):
            cmd.append("--locked")
        if not _has_flag(clippy_opts, {"--profile"}):
            cmd.extend(["--profile", profile])
        if not _has_flag(clippy_opts, {"--target-dir"}):
            cmd.extend(["--target-dir", str(target_dir)])
        if not _has_flag(clippy_opts, _CARGO_TARGET_FLAGS):
            cmd.append("--tests")
        cmd.extend(clippy_opts)
        cmd.extend(clippy_tail)
        run(cmd, env)
        return
    subprocess_test_package = "codex-app-server-subprocess-tests"
    if args.action == "check":
        run(["cargo", "check", "--locked", "--profile", profile,
             *(cargo_args or [
                 "-p", "codex-app-server",
                 "-p", subprocess_test_package,
                 "-p", "codex-core",
                 "-p", "codex-models-manager",
                 "-p", "codex-prompts",
                 "-p", "codex-features",
                 "--tests",
             ])], env, extra_configs=release_configs)
        return
    if args.action == "test" and cargo_args:
        # Focused library checks do not need the app-server or packaged helpers.
        run(["cargo", "test", "--locked", "--profile", profile, *cargo_args], env, extra_configs=release_configs)
        return
    packages = []
    for package, _ in binaries:
        packages.extend(["-p", package])
    suite_targets = []
    if args.action == "test" and not batches:
        packages.extend(["-p", subprocess_test_package])
        suite_targets.extend(["--test", "subprocess"])
        if args.test_filter is not None:
            suite_targets.extend(["--test", "all"])
    selection = ["--locked", "--profile", profile, *packages]
    profile_dir = "debug" if profile == "dev" else profile
    integration_packages = {
        package for (kind, _), filters in batches.items() if kind == "test" for package in filters
    }
    selected_packages = {package for filters in batches.values() for package in filters}
    batch_needs_test_stdio_server = not selected_packages.isdisjoint({"codex-core", "codex-app-server"})
    batch_needs_exec_server = batch_needs_test_stdio_server or subprocess_test_package in integration_packages
    needs_exec_server = args.action == "test" and (not batches or batch_needs_exec_server)
    needs_test_stdio_server = args.action == "test" and (not batches or batch_needs_test_stdio_server)
    stamp_path = output / STAGED_IDENTITY_FILE
    expected_identity = None
    try:
        expected_identity = staging_identity(
            profile, target, output, staged_names, build_configs=staged_configs
        )
    except (OSError, subprocess.CalledProcessError):
        expected_identity = None
    already_staged = (
        expected_identity is not None
        and stamp_path.is_file()
        and stamp_path.read_text().strip() == expected_identity
        and all((output / name).is_file() and (output / name).stat().st_size > 0 for name in staged_names)
        and (not needs_exec_server or (target_dir / profile_dir / "exec-server").is_file())
        and (not needs_test_stdio_server or (target_dir / profile_dir / "test_stdio_server").is_file())
    )
    if not already_staged:
        cargo = ["cargo", "build", *selection]
        for _, binary in binaries:
            cargo.extend(["--bin", binary])
        if needs_exec_server:
            # The subprocess suite starts a separate WebSocket exec-server fixture.
            # It belongs to codex-app-server but is not part of the shipped runtime.
            cargo.extend(["--bin", "exec-server"])
        if needs_test_stdio_server:
            cargo.extend(["-p", "codex-rmcp-client", "--bin", "test_stdio_server"])
        if batches:
            # Match the test graph without building unrelated harnesses via --tests.
            # The default suites already enable these through dev-dependencies
            # (tokio/test-util and core_test_support -> boon -> ahash/default).
            cargo.extend(["-p", "core_test_support", "--features", "tokio/test-util"])
        # Resolve the selected test dependencies alongside the staged runtime.
        cargo.extend(suite_targets)
        run(cargo, env, extra_configs=release_configs)

        output.mkdir(parents=True, exist_ok=True)
        _stage_binaries(target_dir / profile_dir, output, binaries)
        shutil.copy2(RUST / "models-manager/models.json", output / "mekugi-models.json")
        if expected_identity is not None:
            try:
                stamp_path.write_text(expected_identity + "\n")
            except OSError:
                stamp_path.unlink(missing_ok=True)
        else:
            stamp_path.unlink(missing_ok=True)
    if batches:
        use_nextest = shutil.which("cargo-nextest") is not None
        runtime_env = {
            f"CARGO_BIN_EXE_{binary}": str(output / binary) for _, binary in binaries
        }
        if batch_needs_exec_server:
            runtime_env["CARGO_BIN_EXE_exec-server"] = str(target_dir / profile_dir / "exec-server")
        if batch_needs_test_stdio_server:
            runtime_env["CARGO_BIN_EXE_test_stdio_server"] = str(
                target_dir / profile_dir / "test_stdio_server"
            )
            test_home = target_dir / "test-home"
            shutil.rmtree(test_home, ignore_errors=True)
            test_home.mkdir(parents=True, exist_ok=True)
            runtime_env["HOME"] = str(test_home)
            runtime_env["CARGO_HOME"] = os.environ.get("CARGO_HOME", str(Path.home() / ".cargo"))
            runtime_env["RUSTUP_HOME"] = os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup"))
        if use_nextest:
            # Compile once per target even when checking several selectors.
            for (kind, name), filters in batches.items():
                batch_packages = [arg for package in filters for arg in ("-p", package)]
                selector = [f"--{kind}", name] if name else ["--lib"]
                # A live sibling must not mask a renamed suite.
                expressions = []
                for package, patterns in filters.items():
                    dedup = list(dict.fromkeys(patterns))
                    if "" in dedup:
                        expressions.append(f"package(={package})")
                    else:
                        expressions.extend(
                            f"(package(={package}) & {_nextest_substring(pat)})" for pat in dedup
                        )
                # Compile once without runtime CARGO_BIN_EXE_* env vars, then run
                # directly from the captured binary metadata without invoking Cargo again.
                _run_nextest_with_runtime_env(
                    metadata_raw,
                    [
                        "--locked", "--cargo-profile", profile, "--target-dir", str(target_dir),
                        *batch_packages, *selector,
                    ],
                    [["--no-tests=fail", "-E", expr] for expr in expressions],
                    env,
                    runtime_env,
                    extra_configs=release_configs,
                )
            return
        # Cargo applies target selectors to every selected package. Group by
        # selector so e.g. --test all never spills into a library-only package.
        dispatcher = [sys.executable, str(Path(__file__).resolve()), "run-test-harness"]
        runner = f"target.{target}.runner={json.dumps(dispatcher, ensure_ascii=False)}"
        for (kind, name), filters in batches.items():
            packages = [arg for package in filters for arg in ("-p", package)]
            selector = [f"--{kind}", name] if name else ["--lib"]
            run(["cargo", "test", "--locked", "--profile", profile, *packages, *selector,
                 "--", json.dumps(filters), json.dumps(runtime_env)], env, runner_config=runner, extra_configs=release_configs)
        return
    if args.action == "test":
        use_nextest = shutil.which("cargo-nextest") is not None
        test_cmd = (
            ["cargo", "nextest", "run", "--no-fail-fast", "--retries", "0"]
            if use_nextest
            else ["cargo", "test"]
        )
        test_selection = (
            # Nextest can invoke Cargo without the wrapper that selected this directory.
            ["--locked", "--cargo-profile", profile, "--target-dir", str(target_dir), *packages]
            if use_nextest
            else selection
        )
        # Give the suites the staged sibling layout without changing compiler inputs.
        suite_runtime_env = {
            f"CARGO_BIN_EXE_{name}": str(output / name)
            for name in ("mekugi-app-server", "codex-code-mode-host")
        }
        suite_runtime_env["CARGO_BIN_EXE_exec-server"] = str(
            target_dir / profile_dir / "exec-server"
        )
        suite_env = env | suite_runtime_env
        if args.test_filter is None:
            filters = []
        elif use_nextest:
            filters = [args.test_filter]
        else:
            filters = ["--", args.test_filter]
        if args.test_filter is None:
            fork_lib_selection = (
                ["--locked", "--cargo-profile", profile, "--target-dir", str(target_dir)]
                if use_nextest
                else ["--locked", "--profile", profile]
            )
            fork_lib_packages = [arg for pkg in FORK_LIB_PACKAGES for arg in ("-p", pkg)]
            if use_nextest:
                core_lib_expr = " | ".join(_nextest_substring(pat) for pat in CORE_LIB_TEST_FILTERS)
                fork_lib_expr = " | ".join([
                    *(f"package({pkg})" for pkg in FORK_LIB_PACKAGES),
                    f"(package(codex-core) & ({core_lib_expr}))",
                    f"binary_id(codex-core::{CORE_GUIDANCE_TEST})",
                ])
                # One invocation lets Cargo overlap these compiles. The package set
                # matches across both target kinds, so feature resolution is unchanged.
                run(
                    [
                        *test_cmd,
                        *fork_lib_selection,
                        *fork_lib_packages,
                        "-p",
                        "codex-core",
                        "--lib",
                        "--test",
                        CORE_GUIDANCE_TEST,
                        "-E",
                        fork_lib_expr,
                    ],
                    env,
                    extra_configs=release_configs,
                )
                # Run bin unit tests and subprocess integration suite in one parallel nextest pass.
                _run_nextest_with_runtime_env(
                    metadata_raw,
                    [*test_selection, "--bin", "mekugi-app-server", *suite_targets],
                    [[]],
                    env,
                    suite_runtime_env,
                    extra_configs=release_configs,
                )
                return
            run([*test_cmd, *test_selection, "--bin", "mekugi-app-server"], env, extra_configs=release_configs)
            run(
                [
                    *test_cmd,
                    *fork_lib_selection,
                    *fork_lib_packages,
                    "--lib",
                ],
                env,
                extra_configs=release_configs,
            )
            run(
                [
                    *test_cmd,
                    *fork_lib_selection,
                    "-p",
                    "codex-core",
                    "--lib",
                    "--",
                    *CORE_LIB_TEST_FILTERS,
                ],
                env,
                extra_configs=release_configs,
            )
            run(
                [
                    *test_cmd,
                    *fork_lib_selection,
                    "-p",
                    "codex-core",
                    "--test",
                    CORE_GUIDANCE_TEST,
                ],
                env,
                extra_configs=release_configs,
            )
        if use_nextest:
            _run_nextest_with_runtime_env(
                metadata_raw,
                [*test_selection, *suite_targets],
                [filters],
                env,
                suite_runtime_env,
                extra_configs=release_configs,
            )
            return
        run([*test_cmd, *test_selection, *suite_targets, *filters], suite_env, extra_configs=release_configs)
        return
    if args.action == "build":
        print(output)
        return

    package_archive(args.archive.resolve(), output, binaries, spec.is_linux, revision)


def package_archive(archive: Path, output: Path, binaries, is_linux: bool, revision: str):
    archive.parent.mkdir(parents=True, exist_ok=True)
    revision_bytes = (revision + "\n").encode()
    with tarfile.open(archive, "w:gz") as bundle:
        for _, binary in binaries:
            bundle.add(output / binary, arcname=binary)
        for name in ("mekugi-models.json", "gemini-web.ts"):
            bundle.add(output / name, arcname=name)
        for name in ("LICENSE", "NOTICE"):
            bundle.add(CODEX / name, arcname=name)
        bundle.add(RUST / "app-server-protocol/schema", arcname="protocol")
        source = tarfile.TarInfo("SOURCE_REVISION")
        source.size = len(revision_bytes)
        source.mode = 0o644
        bundle.addfile(source, io.BytesIO(revision_bytes))
    print(archive)


def run_test_harness(harness: str, filters: str, runtime_env: str):
    patterns = json.loads(filters)[os.environ["CARGO_PKG_NAME"]]
    os.environ.update(json.loads(runtime_env))
    selected = [] if "" in patterns else list(dict.fromkeys(patterns))
    # libtest succeeds even when a filter selects no runnable tests.
    def listed(*args):
        output = subprocess.check_output([harness, "--list", *args], text=True)
        return {line.removesuffix(": test") for line in output.splitlines() if line.endswith(": test")}

    runnable = listed() - listed("--ignored")
    for pattern in selected or [""]:
        if not any(pattern in name for name in runnable):
            raise SystemExit(f"no runnable tests matching {pattern!r} in {harness}")
    os.execv(harness, [harness, "--", *selected] if selected else [harness])


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["run-test-harness"]:
            run_test_harness(*sys.argv[2:])
        else:
            main()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
