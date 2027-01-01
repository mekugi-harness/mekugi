#!/usr/bin/env python3
"""Run path-scoped verification targets for files changed since a base ref."""

from __future__ import annotations

import argparse
import json
import os
from collections.abc import Iterable
from dataclasses import dataclass
from functools import cache
from pathlib import Path
import re
import shlex
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.10 fallback
    tomllib = None  # type: ignore[assignment]


REPO_ROOT = Path(__file__).resolve().parents[1]
# These runtime packages include retained upstream suites for executables the fork
# does not ship. Production changes use the maintained native regression lane.
NATIVE_RUNTIME_PACKAGES = {
    "codex-core",
    "codex-app-server",
    "codex-app-server-subprocess-tests",
}


COVERAGE_FILE = "scripts/native-coverage.json"


@dataclass(frozen=True)
class Contract:
    tests: tuple[str, ...]
    # Relative to codex-rs. A Rust module owns both foo.rs and foo/**.
    owners: tuple[str, ...] = ()


CONTRACTS = (
    Contract(
        tests=(
            "codex-core:first_request_guidance",
            "codex-core:all=suite::context_annotations::",
            "codex-core:all=suite::token_budget::",
        ),
        owners=(
            "answer-ui/src/figure",
            "code-mode/src/tool_catalog",
            "code-mode-protocol/src/description",
            "core/src/client",
            "core/src/mcp_tool_exposure",
            "core/src/context",
            "core/src/context_manager",
            "core/src/mekugi_guidance",
            "core/src/session",
            "core/src/compact_token_budget",
            "core/src/tools",
            "features/src/lib",
            "models-manager",
            "prompts",
            "protocol/src/prompts",
            "tools/src",
        ),
    ),
    Contract(
        tests=(
            "codex-app-server:all=suite::v2::initialize::",
            "codex-app-server:all=suite::v2::profile_list::",
        ),
        owners=(
            "app-server-protocol/src",
            "app-server-protocol/schema",
            "app-server/src/request_processors",
        ),
    ),
    Contract(
        tests=("codex-app-server:all=suite::v2::gemini_web::",),
        owners=(
            "app-server/src/turn_bridge",
            "code-mode/src/devbox",
            "core/src/gemini",
            "core/src/thread_capabilities",
            "protocol/src/gemini",
            "state/src/runtime/external_backends",
        ),
    ),
    # Additional supported offline suites for weekly checks and imports.
    Contract(
        tests=(
            "codex-app-server:all=suite::v2::thread_name_persistence::",
            "codex-app-server:all=suite::v2::thread_name_websocket::",
            "codex-core:all=suite::scenarios::code_mode_all_tools::",
            "codex-core:all=suite::scenarios::command_sessions::",
            "codex-core:all=suite::scenarios::injected_agent_mail::",
            "codex-core:all=suite::scenarios::mailbox_preemption::",
            "codex-core:all=suite::scenarios::managed_human_approval::",
            "codex-core:all=suite::scenarios::turn_input_agent_message::",
            "codex-core:all=suite::model_visible_layout::",
        ),
    ),
)


def contract_tests() -> set[str]:
    return {test for contract in CONTRACTS for test in contract.tests}


def _owners(path: str) -> set[str]:
    file = Path(path.removesuffix(".rs"))
    return {str(file), *(str(parent) for parent in file.parents if parent != Path("."))}


@dataclass(frozen=True)
class VerificationPlan:
    changed_files: tuple[str, ...]
    runner_tests: bool = False
    formal: bool = False
    webui: bool = False
    gemini_transport: bool = False
    go_packages: tuple[str, ...] = ()
    rust_packages: tuple[str, ...] = ()
    rust_fallback: bool = False
    native_tests: tuple[tuple[str, str], ...] = ()

    def contracts(self) -> list[str]:
        supported = contract_tests()
        return [
            spec
            for flag, spec in self.native_tests
            if flag == "--integration-test" and spec in supported
        ]

    def commands(self, just_bin: str = "just") -> list[list[str]]:
        commands: list[list[str]] = []
        if self.runner_tests:
            commands.extend(
                [
                    [
                        "python3",
                        "-m",
                        "unittest",
                        "scripts/test_affected.py",
                        "runtime/test_build.py",
                    ],
                    ["python3", ".github/scripts/test_native_cache.py"],
                ]
            )
        if self.formal:
            commands.append([just_bin, "formal-check"])
        if self.gemini_transport:
            commands.append([just_bin, "test-gemini-transport"])
        if self.webui:
            commands.append([just_bin, "webui-check"])
        if self.go_packages:
            commands.append([just_bin, "test", *self.go_packages])
        if self.rust_fallback:
            commands.append([just_bin, "test-native"])
        if self.native_tests:
            flags = [arg for spec in self.native_tests for arg in spec]
            commands.append([just_bin, "test-native", *flags])
        if self.rust_packages:
            pkg_flags = [arg for pkg in self.rust_packages for arg in ("-p", pkg)]
            commands.append(
                [just_bin, "test-rust", "--locked", "--fail-fast", *pkg_flags]
            )
        return commands


def _git_nul_paths(args: list[str], repo_root: Path) -> list[str]:
    process = subprocess.run(
        ["git", *args],
        cwd=repo_root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if process.returncode != 0:
        detail = process.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(
            f"git {' '.join(args)} failed: {detail or process.returncode}"
        )
    raw = process.stdout.decode("utf-8", errors="surrogateescape")
    return [entry for entry in raw.split("\0") if entry]


def collect_changed_files(repo_root: Path, base: str) -> list[str]:
    """Return sorted unique repo-relative paths from base...HEAD and local edits."""
    paths: set[str] = set()
    queries = (
        ["diff", "-z", "--name-only", "--no-renames", f"{base}...HEAD"],
        ["diff", "-z", "--name-only", "--no-renames", "--cached"],
        ["diff", "-z", "--name-only", "--no-renames"],
        ["ls-files", "-z", "--others", "--exclude-standard"],
    )
    for query in queries:
        paths.update(_git_nul_paths(query, repo_root))
    return sorted(paths)


def _normalize_rel_path(path: str) -> str:
    return path.replace("\\", "/").removeprefix("./")


def _parse_toml_section(text: str, section: str) -> str:
    """Extract the body of a top-level TOML table for Python 3.10 fallback."""
    header_re = re.compile(r"^\s*(\[\[?)\s*([^\[\]]+?)\s*\]\]?\s*(?:#.*)?$")
    lines: list[str] = []
    in_section = False
    for line in text.splitlines():
        match = header_re.match(line)
        if match:
            in_section = match.group(1) == "[" and match.group(2).strip() == section
            continue
        if in_section:
            lines.append(line)
    return "\n".join(lines)


def _read_workspace_excludes(text: str) -> list[str]:
    if tomllib is not None:
        try:
            data = tomllib.loads(text)
        except tomllib.TOMLDecodeError:
            return []
        excluded = data.get("workspace", {}).get("exclude", [])
        return [item for item in excluded if isinstance(item, str)]
    body = _parse_toml_section(text, "workspace")
    match = re.search(r"(?m)^\s*exclude\s*=\s*\[(.*?)\]", body, re.DOTALL)
    if not match:
        return []
    return [a or b for a, b in re.findall(r'"([^"]+)"|\'([^\']+)\'', match.group(1))]


def _read_package_name(text: str) -> str | None:
    if tomllib is not None:
        try:
            data = tomllib.loads(text)
        except tomllib.TOMLDecodeError:
            return None
        package_name = data.get("package", {}).get("name")
        return package_name if isinstance(package_name, str) and package_name else None
    body = _parse_toml_section(text, "package")
    match = re.search(
        r'(?m)^\s*(?:name|"name"|\'name\')\s*=\s*(?:"([^"]+)"|\'([^\']+)\')',
        body,
    )
    if not match:
        return None
    return match.group(1) or match.group(2)


def _load_rust_excluded_dirs(repo_root: Path) -> frozenset[str]:
    manifest = repo_root / "codex-rs" / "Cargo.toml"
    if not manifest.is_file():
        return frozenset()
    try:
        text = manifest.read_text(encoding="utf-8")
    except OSError:
        return frozenset()
    return frozenset(
        item.replace("\\", "/").strip("/") for item in _read_workspace_excludes(text)
    )


def _is_excluded_rust_dir(
    rel_from_codex_rs: Path, excluded_dirs: frozenset[str]
) -> bool:
    parts = rel_from_codex_rs.parts
    for end in range(1, len(parts) + 1):
        if "/".join(parts[:end]) in excluded_dirs:
            return True
    return False


def _dir_has_go_files(directory: Path) -> bool:
    if not directory.is_dir():
        return False
    return any(
        entry.is_file() and entry.name.endswith(".go") for entry in directory.iterdir()
    )


def resolve_go_package(
    rel_path: str, repo_root: Path, root_dir: str = "mekugi-tui"
) -> str | None:
    """Resolve a changed file under a Go tree to its enclosing package pattern."""
    rel = Path(rel_path)
    root = Path(root_dir)
    if rel == root or root not in rel.parents:
        return None
    cur = rel.parent
    while True:
        full_dir = repo_root / cur
        if _dir_has_go_files(full_dir):
            return f"./{cur.as_posix()}"
        if cur == root or cur.parent == cur:
            return None
        cur = cur.parent


def resolve_rust_package(
    rel_path: str,
    repo_root: Path,
    excluded_dirs: frozenset[str],
) -> str | None:
    """Resolve a changed file under codex-rs/ to its enclosing Cargo package name."""
    rel = Path(rel_path)
    rust_root = Path("codex-rs")
    if rel == rust_root or rust_root not in rel.parents:
        return None
    if rel.parent == rust_root:
        return None
    # Workspace-level config directories under codex-rs/ affect all crates.
    if len(rel.parts) >= 2 and rel.parts[1] in {".cargo", ".config"}:
        return None

    cur = rel.parent
    while cur != rust_root and cur.parent != cur:
        manifest = repo_root / cur / "Cargo.toml"
        if manifest.is_file():
            rel_member = cur.relative_to(rust_root)
            if _is_excluded_rust_dir(rel_member, excluded_dirs):
                return None
            try:
                text = manifest.read_text(encoding="utf-8")
            except OSError:
                return None
            return _read_package_name(text)
        cur = cur.parent
    return None


# The retained Rust suites use ordinary out-of-line modules and #[path] aliases.
_MODULE = re.compile(
    r'^(?:#\[path\s*=\s*"([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))? )?mod (\w+);', re.M
)


@cache
def _native_modules(directory: Path, library: bool) -> dict[Path, tuple[str, ...]]:
    """Index test harness declarations, not test names inferred from filenames."""
    owners: dict[Path, tuple[str, ...]] = {}
    roots = [directory / "lib.rs"] if library else directory.glob("*.rs")
    pending = [(file, (file.stem,)) for file in roots if file.is_file()]
    while pending:
        source, names = pending.pop()
        if source in owners:
            continue
        owners[source] = names
        children = (
            source.parent
            if len(names) == 1 or source.name == "mod.rs"
            else source.with_suffix("")
        )
        for path, module in _MODULE.findall(source.read_text()):
            candidates = (
                (source.parent / path,)
                if path
                else (
                    children / f"{module}.rs",
                    children / module / "mod.rs",
                )
            )
            for child in candidates:
                child = child.resolve()
                if child.is_relative_to(directory) and child.is_file():
                    pending.append((child, (*names, module)))
                    break
    return owners


def _native_inventory(root: Path) -> tuple[set[str], set[str], set[str], set[str]]:
    """Discover owners and test registrations independently of selection policy."""
    workspace = root / "codex-rs"
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--no-deps", "--frozen"],
        cwd=workspace,
    )
    crates: set[str] = set()
    package_tests: set[str] = set()
    suites: set[str] = set()
    for package in json.loads(metadata)["packages"]:
        directory = Path(package["manifest_path"]).parent
        crates.add(str(directory.relative_to(workspace)))
        for target in package["targets"]:
            if "test" not in target["kind"]:
                continue
            spec = f"{package['name']}:{target['name']}"
            if package["name"] not in NATIVE_RUNTIME_PACKAGES:
                package_tests.add(spec)
                continue
            suites.add(spec)
            tests = directory / "tests"
            modules = _native_modules(tests, False)
            if modules.get(Path(target["src_path"])) != (target["name"],):
                raise RuntimeError(f"unsupported native test layout: {spec}")
            for name, *parts in modules.values():
                if name == target["name"] and parts:
                    suites.add(f"{spec}={'::'.join(parts)}::")

    paths = _git_nul_paths(
        [
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "codex-rs",
        ],
        root,
    )
    owners: set[str] = set()
    for path in paths:
        if (
            not path.endswith(("_tests.rs", "/tests.rs", ".snap"))
            and (root / path).is_file()
        ):
            owners.update(_owners(path.removeprefix("codex-rs/")))
    return crates, owners, package_tests, suites


def check_coverage(root: Path) -> None:
    inventory = json.loads((root / COVERAGE_FILE).read_text())
    crates, owners, package_tests, suites = _native_inventory(root)
    # Require an explicit decision at each src boundary, even inside a
    # crate with a broad contract. Children inherit without inventory churn.
    modules = {
        owner
        for owner in owners
        if owner.rpartition("/")[0].endswith("/src")
        and owner.rsplit("/", 2)[0] in crates
    }
    defaults = {
        f"{crate}/src/{module}"
        for crate, names in inventory["other_modules"].items()
        for module in names
    }
    producers = {owner for contract in CONTRACTS for owner in contract.owners}
    supported = contract_tests()
    retained = set(inventory["retained"])
    errors = []
    for label, actual, declared in (
        ("crate", crates, set(inventory["other_modules"])),
        ("module", modules - producers, defaults),
        ("producer", producers & owners, producers),
        ("package test", package_tests, set(inventory["package_tests"])),
        ("suite", suites - supported, retained),
        ("contract test", suites & supported, supported),
    ):
        for name in sorted(actual - declared):
            errors.append(f"unclassified {label}: {name}")
        for name in sorted(declared - actual):
            errors.append(f"stale {label}: {name}")
    if errors:
        raise RuntimeError(
            f"update CONTRACTS in scripts/affected.py or {COVERAGE_FILE}:\n"
            + "\n".join(errors)
        )


def _native_test(rel_path: str, root: Path, package: str) -> tuple[str, str] | None:
    path = root / rel_path
    crate = root.joinpath(*Path(rel_path).parts[:2])
    tests = crate / "tests"
    if not path.is_file():
        return None
    if path.is_relative_to(crate / "src") and path.suffix == ".snap":
        # Library snapshots can retain older module names. Insta records the
        # actual owning Rust source in the header, relative to the workspace.
        with path.open() as snapshot:
            if snapshot.readline().rstrip() != "---":
                return None
            for line in snapshot:
                if line.rstrip() == "---":
                    break
                if line.startswith("source: "):
                    owner = (
                        root / "codex-rs" / line.removeprefix("source: ").strip()
                    ).resolve()
                    if owner.is_relative_to(crate / "src") and owner.is_file():
                        path = owner
                    break
    if path.is_relative_to(crate / "src") and path.suffix == ".rs":
        # Keep changed in-library tests: the fork regression lane alone would
        # miss a new module of unit tests. No guessed non-existent filters.
        if re.search(
            r"^\s*#\[(?:(?:\w+::)*test(?:\(|\])|(?:\w+::)*test_case\()",
            path.read_text(),
            re.M,
        ):
            names = _native_modules(crate / "src", True).get(path, ())
            if names:
                spec = (
                    package
                    if len(names) == 1
                    else f"{package}={'::'.join(names[1:])}::"
                )
                return ("--lib-test", spec)
    if not path.is_relative_to(tests):
        return None
    if path.suffix == ".snap":
        # Insta names encode target, module path and then the snapshot name.
        names = tuple(path.stem.split("__")[:-1])
        if not names or names not in _native_modules(tests, False).values():
            return None
    else:
        if path.suffix != ".rs" or path.name == "mod.rs":
            return None
        names = _native_modules(tests, False).get(path, ())
    # Aggregate harness and registration changes use the maintained lane.
    if not names or names in {("all",), ("subprocess",)}:
        return None
    target, *module = names
    selection = f"{package}:{target}"
    return (
        "--integration-test",
        f"{selection}={'::'.join(module)}::" if module else selection,
    )


def plan_affected(
    changed_files: Iterable[str], repo_root: Path = REPO_ROOT
) -> VerificationPlan:
    """Map changed repository-relative file paths to affected verification targets."""
    repo_root = repo_root.resolve()
    normalized = tuple(sorted({_normalize_rel_path(p) for p in changed_files if p}))
    formal = False
    webui = False
    gemini_transport = False
    go_workspace = False
    go_packages: set[str] = set()
    rust_packages: set[str] = set()
    rust_fallback = False
    native_tests: set[tuple[str, str]] = set()
    excluded_rust_dirs: frozenset[str] | None = None

    for rel_path in normalized:
        if rel_path.startswith(
            ("formal/", "codex-rs/shell-guard/", "codex-rs/change-history/")
        ) or rel_path in {
            "mekugi-tui/backends/codex/binding/conversation_questions.go",
            "mekugi-webui/app/src/lib/questions.ts",
        }:
            formal = True

        if rel_path == "justfile":
            go_packages.add("./mekugi-tui/apps/mekugi/cmd/workspace")

        if rel_path in {"go.mod", "go.sum"}:
            go_workspace = True
            continue
        if rel_path.startswith("mekugi-webui/"):
            webui = True
            rel = Path(rel_path)
            if len(rel.parts) == 2 and rel.suffix == ".go":
                go_packages.add("./mekugi-webui")
            continue

        if rel_path.startswith("internal/gemini/"):
            gemini_transport = True
            continue

        if rel_path.startswith(("internal/", "mekugi-tui/")):
            if go_workspace:
                continue
            root_dir = "internal" if rel_path.startswith("internal/") else "mekugi-tui"
            pkg = resolve_go_package(rel_path, repo_root, root_dir=root_dir)
            if pkg is None:
                go_workspace = True
            else:
                go_packages.add(pkg)
            continue

        if rel_path.startswith("codex-rs/"):
            if not rel_path.endswith(("_tests.rs", "/tests.rs", ".snap")):
                owners = _owners(rel_path.removeprefix("codex-rs/"))
                for contract in CONTRACTS:
                    if not owners.isdisjoint(contract.owners):
                        native_tests.update(
                            ("--integration-test", spec) for spec in contract.tests
                        )
            if excluded_rust_dirs is None:
                excluded_rust_dirs = _load_rust_excluded_dirs(repo_root)
            pkg = resolve_rust_package(rel_path, repo_root, excluded_rust_dirs)
            if pkg is None:
                rust_fallback = True
            elif pkg in NATIVE_RUNTIME_PACKAGES:
                target = _native_test(rel_path, repo_root, pkg)
                if target:
                    native_tests.add(target)
                if not target or target[0] == "--lib-test":
                    rust_fallback = True
            else:
                rust_packages.add(pkg)
            if (
                rel_path.startswith("codex-rs/app-server-protocol/schema/json/")
                or rel_path
                == "codex-rs/app-server-protocol/schema/precomputed/app-server-exports-experimental.json.zst"
            ):
                go_packages.add("./mekugi-tui/apps/mekugi/internal/launch")
                go_packages.add("./mekugi-tui/backends/codex/binding")
            if rel_path.startswith("codex-rs/app-server-protocol/schema/typescript/"):
                webui = True

    # The default native lane already runs all app-server binary tests.
    if not rust_fallback and (
        any(path.startswith("internal/acpbridge/agy_agent.md") for path in normalized)
        or rust_packages.intersection(
            {"codex-code-mode-protocol", "codex-tools", "codex-models-manager"}
        )
    ):
        native_tests.add(
            (
                "--bin-test",
                "codex-app-server:mekugi-app-server=agy_agent_matches_mcp_catalog",
            )
        )

    resolved_go = ("./...",) if go_workspace else tuple(sorted(go_packages))
    resolved_rust = tuple(sorted(rust_packages))
    return VerificationPlan(
        changed_files=normalized,
        runner_tests=not set(normalized).isdisjoint(
            {
                COVERAGE_FILE,
                "scripts/affected.py",
                "scripts/test_affected.py",
                ".githooks/pre-commit",
                "runtime/build.py",
                "runtime/test_build.py",
                ".github/scripts/native-keys.py",
                ".github/scripts/plan-native.sh",
                ".github/scripts/test_native_cache.py",
                ".github/workflows/release.yml",
            }
        ),
        formal=formal,
        webui=webui,
        gemini_transport=gemini_transport,
        go_packages=resolved_go,
        rust_packages=resolved_rust,
        rust_fallback=rust_fallback,
        native_tests=tuple(sorted(native_tests)),
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "base_pos",
        nargs="?",
        default=None,
        help="git base ref to diff against (default: origin/main)",
    )
    parser.add_argument(
        "--base",
        dest="base_flag",
        default=None,
        help="git base ref to diff against (overrides positional base)",
    )
    parser.add_argument(
        "--just",
        dest="just_bin",
        default="just",
        help="just executable path to invoke",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print affected verification commands without executing them",
    )
    parser.add_argument(
        "--native-contracts",
        metavar="BASE",
        help="print native test selectors for BASE to HEAD, or 'all' for periodic checks",
    )
    parser.add_argument(
        "--check-coverage",
        action="store_true",
        help="check native owners and test registrations without running tests",
    )
    args = parser.parse_args(argv)
    args.base = args.base_flag or args.base_pos or "origin/main"
    return args


def ci_contracts(base: str) -> list[str]:
    if base == "all":
        return sorted(contract_tests())
    # CI may have a shallow checkout. Compare the final tree (including any
    # snapshot commits) directly to the event base, not just the last commit.
    paths = _git_nul_paths(
        ["diff", "-z", "--name-only", "--no-renames", base, "HEAD", "--"], REPO_ROOT
    )
    return plan_affected(paths, REPO_ROOT).contracts()


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.check_coverage or args.native_contracts is not None:
            check_coverage(REPO_ROOT)
        if args.check_coverage:
            return 0
        if args.native_contracts is not None:
            specs = ci_contracts(args.native_contracts)
            print(" ".join(f"--integration-test {spec}" for spec in specs))
            return 0
        changed = collect_changed_files(REPO_ROOT, args.base)
        if any(
            path.startswith("codex-rs/")
            or path
            in {
                COVERAGE_FILE,
                "scripts/affected.py",
                "scripts/test_affected.py",
                ".github/workflows/release.yml",
            }
            for path in changed
        ):
            check_coverage(REPO_ROOT)
    except (RuntimeError, subprocess.CalledProcessError, OSError, ValueError) as error:
        print(f"affected: {error}", file=sys.stderr)
        return 1

    plan = plan_affected(changed, REPO_ROOT)
    if (
        not args.dry_run
        and plan.contracts()
        and "CODEX_SANDBOX_NETWORK_DISABLED" in os.environ
    ):
        print(
            "affected: native contracts require local mock servers; network disabled",
            file=sys.stderr,
        )
        return 1
    commands = plan.commands(just_bin=args.just_bin)
    if not commands:
        print(
            f"No affected verification targets for {len(plan.changed_files)} changed file(s) "
            f"(base: {args.base}); skipping."
        )
        return 0

    for command in commands:
        rendered = shlex.join(command)
        if args.dry_run:
            print(f"[dry-run] {rendered}")
            continue
        print(f"==> {rendered}", flush=True)
        process = subprocess.run(
            command,
            cwd=REPO_ROOT,
            check=False,
            env={**os.environ, "INSTA_UPDATE": "no"},
        )
        if process.returncode != 0:
            return process.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
