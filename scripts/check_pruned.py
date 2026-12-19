"""Reject restored Codex paths, workspace members and static registrations."""

import os
from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
POLICY = Path("scripts/pruned-surfaces.toml")
CARGO = Path("codex-rs/Cargo.toml")
PROTOCOL = Path("codex-rs/app-server-protocol/src/protocol/common.rs")
TOOLS = Path("codex-rs/core/src/tools")
SPECS = Path("codex-rs/tools/src")

# Match the declaration forms used by upstream, including multiline calls.
TOOL_NAME = re.compile(
    r"(?:\bToolName::plain\s*\(|\bToolName::namespaced\s*\([^,()]+,"
    r"|\bname\s*:|\bconst\s+\w*TOOL_NAME\s*:\s*&str\s*=|\btool_name\s*\()"
    r'\s*"(\w+)"'
)
HANDLER = re.compile(
    r"(?:\bregistry\s*\.\s*add(?:_with_exposure)?|\bArc::new)\s*\(\s*(\w+)\b"
)
METHOD = re.compile(r'=>\s*"([\w/]+)"\s*[{(]')

# Ignore comments and embedded examples. Keep simple quoted identifiers.
NON_CODE = re.compile(
    r'//[^\n]*|/\*.*?\*/|\br(#*)".*?"\1|\'"\'|"(?:\\.|[^"\\])*"', re.DOTALL
)
INLINE_TESTS = re.compile(
    r"^#\[cfg\(test\)\]\s*mod tests\s*\{(?:[^\n]*\}|.*?^})", re.M | re.S
)


def declarations(path, patterns):
    source = (ROOT / path).read_text(encoding="utf-8")
    if not any(name in source for _, names in patterns for name in names):
        return

    def mask(match):
        token = match[0]
        if identifier := re.fullmatch(r'(?:r#*)?("[\w/]+")#*', token):
            return identifier[1]
        return " " + "\n" * token.count("\n")

    code = INLINE_TESTS.sub(mask, NON_CODE.sub(mask, source))
    for pattern, names in patterns:
        for match in pattern.finditer(code):
            if match[1] in names:
                line = code.count("\n", 0, match.start(1)) + 1
                yield f"{path}:{line}: retired declaration {match[1]}"


def read_toml(path):
    try:
        return tomllib.loads((ROOT / path).read_text(encoding="utf-8"))
    except ValueError as error:
        raise SystemExit(f"{path}: {error}") from error


def violations():
    policy = read_toml(POLICY)
    tools = policy.get("tools")
    if not isinstance(tools, dict) or not tools:
        raise SystemExit(f"{POLICY}: expected a nonempty tools table")
    for key in ("paths", "crates", "methods", "tools"):
        items = [*tools, *tools.values()] if key == "tools" else policy.get(key)
        if (
            not isinstance(items, list)
            or not items
            or not all(isinstance(item, str) and item.strip() for item in items)
        ):
            raise SystemExit(f"{POLICY}: invalid or missing {key}")

    retired = {Path(path) for path in policy["paths"]}
    retired.update(CARGO.parent / crate for crate in policy["crates"])
    for path in sorted(retired):
        try:
            (ROOT / path).lstat()
        except FileNotFoundError:
            continue
        yield f"{path}: retired path"

    workspace = read_toml(CARGO).get("workspace")
    if not isinstance(workspace, dict) or "members" not in workspace:
        raise SystemExit(f"{CARGO}: missing workspace.members")
    for key in ("members", "default-members"):
        members = workspace.get(key, [])
        if not isinstance(members, list) or not all(
            isinstance(m, str) for m in members
        ):
            raise SystemExit(f"{CARGO}: invalid workspace.{key}")
        for member in members:
            path = Path(os.path.normpath(CARGO.parent / member))
            if path in retired or retired.intersection(path.parents):
                yield f"{CARGO}: retired workspace.{key} entry {member!r}"

    yield from declarations(PROTOCOL, [(METHOD, policy["methods"])])
    patterns = [(TOOL_NAME, tools), (HANDLER, tools.values())]
    for directory, entry in ((TOOLS, "spec_plan.rs"), (SPECS, "lib.rs")):
        if not (ROOT / directory / entry).is_file():
            raise SystemExit(f"{directory / entry}: missing tool source")
        for source in sorted((ROOT / directory).rglob("*.rs")):
            path = source.relative_to(ROOT)
            if (
                path.name == "tests.rs"
                or path.name.endswith("_tests.rs")
                or "tests" in path.parts
            ):
                continue
            yield from declarations(path, patterns)


if __name__ == "__main__":
    try:
        errors = list(violations())
    except OSError as error:
        raise SystemExit(str(error)) from error
    if errors:
        print(
            "Remove restored Codex surfaces before importing:",
            *errors,
            sep="\n",
            file=sys.stderr,
        )
        sys.exit(1)
