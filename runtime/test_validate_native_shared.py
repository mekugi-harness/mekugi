"""Exercise launcher routing and isolated Git/lease behavior without a Rust build."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest


LAUNCHER = Path(__file__).resolve().with_name("validate_native_shared.py")
SH = """#!/bin/sh
set -eu
case "${0##*/}" in
  cargo)
    case "$1" in
      metadata) printf '{"target_directory":"%s"}\n' "$(cat "$HOME/target")" ;;
      --version) printf 'cargo-fixture\n' ;;
      *) exit 99 ;;
    esac ;;
  rustc) printf 'rustc-fixture\n' ;;
  just)
    if [ "$1" = --version ]; then printf 'just-fixture\n'; exit; fi
    test "${CARGO_TARGET_DIR-unset}" = unset
    test "$PWD" = "$HOME/slot/checkout"
    printf '%s\n' "$*" >> "$HOME/commands"
    git rev-parse HEAD >> "$HOME/revisions"
    mkdir -p "$(cat "$HOME/target")"
    touch "$(cat "$HOME/target")/artifact"
    if [ -e "$HOME/block" ]; then
      touch "$HOME/entered"
      until [ -e "$HOME/release" ]; do sleep .03; done
      exit 19
    fi ;;
  *) exit 99 ;;
esac
"""


class StableNativeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.source = self.root / "source"
        self.source.mkdir()
        self.slot = self.root / "slot"
        self.tools = self.root / "bin"
        self.tools.mkdir()
        for name in ("cargo", "rustc", "just"):
            p = self.tools / name
            p.write_text(SH)
            p.chmod(0o700)
        self.env = dict(
            os.environ, HOME=str(self.root), PATH=f"{self.tools}:{os.environ['PATH']}",
            # Empty private HOME plus clean environment; no inherited dotfiles.
            GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1",
            GIT_AUTHOR_NAME="test", GIT_AUTHOR_EMAIL="test@invalid",
            GIT_COMMITTER_NAME="test", GIT_COMMITTER_EMAIL="test@invalid",
            CARGO_TARGET_DIR="/do-not-use-this", CARGO_HOME=str(self.root / ".cargo"),
        )
        (self.root / "target").write_text(str(self.slot / "checkout/codex-rs/target"))
        (self.source / "codex-rs").mkdir()
        (self.source / "codex-rs/Cargo.toml").write_text("[workspace]\n")
        (self.source / ".gitignore").write_text("/codex-rs/target/\n")
        self.git("init", "-q")
        self.git("add", ".")
        self.git("commit", "-qm", "initial")
        self.revision = self.git("rev-parse", "HEAD").strip()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.source, env=self.env, text=True)

    def cmd(self, *extra, slot=None):
        return [sys.executable, LAUNCHER, "--slot", slot or self.slot,
                "--environment-id", "ci-fixture", "--min-free-gib", "1",
                "--lib-test", "codex-core=some::case", *extra]

    def invoke(self, *extra, slot=None):
        return subprocess.run(
            self.cmd(*extra, slot=slot), cwd=self.source, env=self.env,
            text=True, capture_output=True, timeout=10,
        )

    def assert_ok(self, result):
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_real_git_routes_exact_revisions_and_consumes_at_same_checkout(self):
        for _ in range(2):
            self.assert_ok(self.invoke())
        (self.source / "codex-rs/Cargo.toml").write_text("[workspace]\n# one edit\n")
        self.git("commit", "-qam", "one source edit")
        newer = self.git("rev-parse", "HEAD").strip()
        self.assert_ok(self.invoke())
        self.assertEqual((self.root / "revisions").read_text().splitlines(),
                         [self.revision, self.revision, newer])
        self.assertEqual((self.root / "commands").read_text().splitlines(),
                         ["test-native --profile dev-small --lib-test codex-core=some::case"] * 3)
        self.assertEqual(self.git("status", "--porcelain"), "")

    def test_dirty_source_bad_target_and_changed_environment_fail_closed(self):
        (self.source / "untracked").touch()
        result = self.invoke()
        self.assertEqual(result.returncode, 1)
        self.assertIn("untracked", result.stderr)
        (self.source / "untracked").unlink()
        (self.root / "target").write_text(str(self.root / "foreign-target"))
        result = self.invoke()
        self.assertEqual(result.returncode, 1)
        self.assertIn("not isolated", result.stderr)
        (self.root / "target").write_text(str(self.slot / "checkout/codex-rs/artifacts"))
        result = self.invoke()
        self.assertEqual(result.returncode, 1)
        self.assertIn("must be Git-ignored", result.stderr)
        self.assertFalse((self.slot / "checkout/codex-rs/artifacts").exists())
        (self.root / "target").write_text(str(self.slot / "checkout/codex-rs/target"))
        self.assert_ok(self.invoke())
        result = self.invoke("--environment-id", "changed")
        self.assertEqual(result.returncode, 1)
        self.assertIn("build inputs changed", result.stderr)
        (self.slot / "checkout/unknown").touch()
        self.assertIn("untracked", self.invoke().stderr)
        self.assertEqual((self.root / "revisions").read_text().splitlines(), [self.revision])

    def test_busy_through_test_consumption_and_failure_releases_slot(self):
        (self.root / "block").touch()
        with subprocess.Popen(
            self.cmd(), cwd=self.source, env=self.env, text=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ) as child:
            try:
                end = time.monotonic() + 5
                while not (self.root / "entered").exists() and time.monotonic() < end:
                    time.sleep(.03)
                self.assertTrue((self.root / "entered").exists())
                busy = self.invoke()
                self.assertEqual(busy.returncode, 75)
                self.assertIn("slot is busy", busy.stderr)
            finally:
                (self.root / "release").touch()
            self.assertEqual(child.wait(5), 19)
        (self.root / "block").unlink()
        self.assert_ok(self.invoke())

    def test_budget_and_ownership_guard(self):
        self.assertIn("required 1000000 GiB free", self.invoke("--min-free-gib", "1000000").stderr)
        self.assertFalse((self.slot / "checkout").exists())
        foreign = self.root / "foreign"
        foreign.mkdir()
        foreign.chmod(0o755)
        symlink = self.root / "link"
        symlink.symlink_to(foreign, target_is_directory=True)
        for slot in (symlink, foreign):
            self.assertIn("private, owned directory", self.invoke(slot=slot).stderr)
        self.assertFalse((self.root / "commands").exists())


if __name__ == "__main__":
    unittest.main()
