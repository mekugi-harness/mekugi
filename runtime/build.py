#!/usr/bin/env python3
"""Check, build, test and package the native runtime without installing it."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile


CODEX = Path(__file__).resolve().parent.parent
RUST = CODEX / "codex-rs"
STAGED_IDENTITY_FILE = ".staged-identity"
STAGED_IDENTITY_ROOTS = (".cargo", "codex-rs", "scripts/codex_package", "third_party/v8", "runtime/build.py")


def staging_identity(profile: str, target: str, output: Path, staged_names: set[str]) -> str:
    excluded = {(output / name).resolve() for name in staged_names | {STAGED_IDENTITY_FILE}}
    digest = hashlib.sha256()
    digest.update(f"{profile}\0{target}\0".encode())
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


def run(args, env, *, runner_config=None):
    args = list(args)
    env = dict(env)
    separator = args.index("--") if "--" in args else len(args)
    options = []
    global_options = ["--config", runner_config] if runner_config else []
    # sccache hashes CARGO_* variables, even when their values merely restate
    # Cargo configuration. Pass these overrides as options instead.
    target_dir = env.pop("CARGO_TARGET_DIR", None)
    if target_dir is not None and not any(
        arg == "--target-dir" or arg.startswith("--target-dir=")
        for arg in args[:separator]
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
    args[separator:separator] = options
    args[1:1] = global_options
    subprocess.run(args, cwd=RUST, env=env, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "build", "test", "package"))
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
    profile = args.profile or ("dev-small" if args.action in {"check", "test"} else "release")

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
    if spec.is_linux:
        binaries.append(("codex-bwrap", "bwrap"))
    output = args.output.resolve()
    staged_names = {*(binary for _, binary in binaries), "mekugi-models.json"}
    if args.reuse_staged:
        required = [*(binary for _, binary in binaries), "mekugi-models.json"]
        missing = [name for name in required if not (output / name).is_file() or (output / name).stat().st_size == 0]
        if missing:
            raise RuntimeError(
                f"cannot reuse staged native runtime in {output}: missing {', '.join(missing)}"
            )
        stamp_path = output / STAGED_IDENTITY_FILE
        expected_identity = staging_identity(profile, target, output, staged_names)
        actual_identity = stamp_path.read_text().strip() if stamp_path.is_file() else ""
        if actual_identity != expected_identity:
            raise RuntimeError(
                f"cannot reuse staged native runtime in {output}: staged identity does not match current checkout/profile"
            )
        package_archive(args.archive.resolve(), output, binaries, spec.is_linux)
        return
    env = dict(os.environ)
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=RUST, env=env, text=True,
    ))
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
    # Cargo's test loader can find a host-local shared OpenSSL that an extracted
    # package cannot. Link its static archives into both runtime executables.
    env["OPENSSL_STATIC"] = "1"
    # Package Cargo outputs directly; never strip bwrap after an integrity hash
    # may have been compiled into the server.
    env.setdefault("CARGO_PROFILE_RELEASE_STRIP", "symbols")
    if args.action == "build" and not args.profile:
        env.setdefault("CARGO_PROFILE_RELEASE_LTO", "off")
    v8_cache_root = (
        Path(env["CODEX_V8_CACHE_ROOT"])
        if env.get("CODEX_V8_CACHE_ROOT")
        else target_dir / "v8-artifacts"
    )
    env.update(resolve_codex_v8_cargo_env(spec, cache_root=v8_cache_root))
    if args.action in {"check", "test"}:
        env.pop("BASH_ENV", None)
        env.pop("MEKUGI_EXEC_TRACK", None)
        # Match the fork's test runner: large async test futures need this stack.
        env.setdefault("RUST_MIN_STACK", "8388608")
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
             ])], env)
        return
    if args.action == "test" and cargo_args:
        # Focused library checks do not need the app-server or packaged helpers.
        run(["cargo", "test", "--locked", "--profile", profile, *cargo_args], env)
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
    cargo = ["cargo", "build", *selection]
    for _, binary in binaries:
        cargo.extend(["--bin", binary])
    batch_needs_exec_server = any(
        kind == "test" and subprocess_test_package in packages for (kind, _), packages in batches.items()
    )
    if args.action == "test" and (not batches or batch_needs_exec_server):
        # The subprocess suite starts a separate WebSocket exec-server fixture.
        # It belongs to codex-app-server but is not part of the shipped runtime.
        cargo.extend(["--bin", "exec-server"])
    # Resolve the selected test dependencies alongside the staged runtime.
    cargo.extend(suite_targets)
    run(cargo, env)

    profile_dir = "debug" if profile == "dev" else profile
    output.mkdir(parents=True, exist_ok=True)
    for _, binary in binaries:
        shutil.copy2(target_dir / profile_dir / binary, output / binary)
    shutil.copy2(RUST / "models-manager/models.json", output / "mekugi-models.json")
    stamp_path = output / STAGED_IDENTITY_FILE
    try:
        stamp_path.write_text(staging_identity(profile, target, output, staged_names) + "\n")
    except (OSError, subprocess.CalledProcessError):
        stamp_path.unlink(missing_ok=True)
    if batches:
        # Cargo applies target selectors to every selected package. Group by
        # selector so e.g. --test all never spills into a library-only package.
        dispatcher = [sys.executable, str(Path(__file__).resolve()), "run-test-harness"]
        runner = f"target.{target}.runner={json.dumps(dispatcher, ensure_ascii=False)}"
        runtime_env = {
            f"CARGO_BIN_EXE_{binary}": str(output / binary) for _, binary in binaries
        }
        if batch_needs_exec_server:
            runtime_env["CARGO_BIN_EXE_exec-server"] = str(target_dir / profile_dir / "exec-server")
        for (kind, name), filters in batches.items():
            packages = [arg for package in filters for arg in ("-p", package)]
            selector = [f"--{kind}", name] if name else ["--lib"]
            run(["cargo", "test", "--locked", "--profile", profile, *packages, *selector,
                 "--", json.dumps(filters), json.dumps(runtime_env)], env, runner_config=runner)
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
        if args.test_filter is None:
            filters = []
        elif use_nextest:
            filters = [args.test_filter]
        else:
            filters = ["--", args.test_filter]
        if args.test_filter is None:
            run([*test_cmd, *test_selection, "--bin", "mekugi-app-server"], env)
            fork_lib_selection = (
                ["--locked", "--cargo-profile", profile, "--target-dir", str(target_dir)]
                if use_nextest
                else ["--locked", "--profile", profile]
            )
            run(
                [
                    *test_cmd,
                    *fork_lib_selection,
                    "-p",
                    "codex-models-manager",
                    "-p",
                    "codex-features",
                    "-p",
                    "codex-prompts",
                    "--lib",
                ],
                env,
            )
        # Give the suites the staged sibling layout without changing compiler inputs.
        suite_env = env | {
            f"CARGO_BIN_EXE_{name}": str(output / name)
            for name in ("mekugi-app-server", "codex-code-mode-host")
        }
        suite_env["CARGO_BIN_EXE_exec-server"] = str(
            target_dir / profile_dir / "exec-server"
        )
        run([*test_cmd, *test_selection, *suite_targets, *filters], suite_env)
        return
    if args.action == "build":
        print(output)
        return

    package_archive(args.archive.resolve(), output, binaries, spec.is_linux)


def package_archive(archive: Path, output: Path, binaries, is_linux: bool):
    archive.parent.mkdir(parents=True, exist_ok=True)
    revision = subprocess.check_output(
        ["git", "describe", "--always", "--dirty", "--abbrev=40"], cwd=CODEX
    ).strip() + b"\n"
    with tarfile.open(archive, "w:gz") as bundle:
        for _, binary in binaries:
            bundle.add(output / binary, arcname=binary)
        bundle.add(output / "mekugi-models.json", arcname="mekugi-models.json")
        for name in ("LICENSE", "NOTICE"):
            bundle.add(CODEX / name, arcname=name)
        if is_linux:
            bundle.add(RUST / "vendor/bubblewrap/COPYING", arcname="licenses/bubblewrap.txt")
        bundle.add(RUST / "app-server-protocol/schema", arcname="protocol")
        source = tarfile.TarInfo("SOURCE_REVISION")
        source.size = len(revision)
        source.mode = 0o644
        bundle.addfile(source, io.BytesIO(revision))
    print(archive)


def run_test_harness(harness: str, filters: str, runtime_env: str):
    patterns = json.loads(filters)[os.environ["CARGO_PKG_NAME"]]
    os.environ.update(json.loads(runtime_env))
    selected = [] if "" in patterns else list(dict.fromkeys(patterns))
    os.execv(harness, [harness, "--", *selected] if selected else [harness])


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["run-test-harness"]:
            run_test_harness(*sys.argv[2:])
        else:
            main()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
