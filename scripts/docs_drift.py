#!/usr/bin/env python3
"""Report user-facing feat commits since the last README.md and docs/guide/ updates."""

from __future__ import annotations

import argparse
from collections import defaultdict
import re
import subprocess
import sys

FEAT_RE = re.compile(r"^(?P<sha>[0-9a-f]+)\s+(?P<date>\d{4}-\d{2}-\d{2})\s+feat(?:\((?P<scope>[^)]+)\))?!?:\s*(?P<msg>.+)$")


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], text=True).strip()


def report_target(label: str, paths: list[str]) -> int:
    last = git("log", "-n", "1", "--format=%H %ad %s", "--date=short", "--", *paths)
    if not last:
        print(f"=== {label}: no prior commit found ===")
        return 0
    sha = last.split()[0]
    total = int(git("rev-list", "--count", f"{sha}..HEAD") or "0")
    lines = git(
        "log",
        "--format=%h %ad %s",
        "--date=short",
        f"{sha}..HEAD",
    ).splitlines()
    grouped: dict[str, list[str]] = defaultdict(list)
    for line in lines:
        m = FEAT_RE.match(line)
        if not m:
            continue
        scope = m.group("scope") or "general"
        grouped[scope].append(f"  - {m.group('sha')} ({m.group('date')}): {m.group('msg')}")
    feat_count = sum(len(v) for v in grouped.values())
    print(f"=== {label} ===")
    print(f"Last update: {last}")
    print(f"Commits since: {total} total, {feat_count} feat commit(s)")
    for scope in sorted(grouped):
        print(f"[{scope}]")
        for item in grouped[scope]:
            print(item)
    print()
    return feat_count


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--fail-on-drift",
        action="store_true",
        help="Exit nonzero when feat commits have landed since the last README.md or docs/guide/ update.",
    )
    args = parser.parse_args()
    readme_drift = report_target("README.md", ["README.md"])
    guide_drift = report_target("docs/guide/", ["docs/guide"])
    if args.fail_on_drift and (readme_drift > 0 or guide_drift > 0):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
