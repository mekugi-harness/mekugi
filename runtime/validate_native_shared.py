#!/usr/bin/env python3
"""Opt-in, serialized validation of committed Mekugi revisions."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys


SELECTOR = re.compile(r"[a-zA-Z0-9_-]+(?::[a-zA-Z0-9_-]+)?(?:=[a-zA-Z0-9_:.-]*)?")
BUILD_REVISION_FILES = (
    "rust-toolchain.toml", "rust-toolchain", "mise.toml", ".mise.toml", "mise.lock",
    "codex-rs/rust-toolchain.toml", "codex-rs/rust-toolchain", "codex-rs/Cargo.lock",
)


def output(args, cwd, env):
    return subprocess.check_output(args, cwd=cwd, env=env, text=True).strip()


def git(cwd, env, *args):
    return output(["git", "-c", "core.hooksPath=/dev/null", *args], cwd, env)


def compatibility(repo, checkout, env, environment_id):
    rust = checkout / "codex-rs"
    record = [
        str(repo), environment_id, env,
        output(["rustc", "-vV"], rust, env),
        output(["cargo", "--version", "--verbose"], rust, env),
        output(["just", "--version"], checkout, env),
    ]
    # Home dependency contents are deliberately not copied. Identify common
    # host tools mechanically, and require the operator to epoch native inputs.
    for name in ("rustc", "cargo", "just", "cc", "ld", "mold", "ar", "pkg-config"):
        executable = shutil.which(name, path=env.get("PATH"))
        if executable:
            path = Path(executable).resolve()
            info = path.stat()
            record.append((name, executable, str(path), info.st_size, info.st_mtime_ns))
    candidates = [checkout / name for name in BUILD_REVISION_FILES]
    config_roots = [Path(env.get("CARGO_HOME", Path(env["HOME"]) / ".cargo"))]
    config_roots += [p / ".cargo" for p in (rust, *rust.parents)]
    for root in config_roots:
        candidates.extend(root / name for name in ("config", "config.toml"))
    for path in sorted(set(candidates)):
        if path.exists():
            contents = path.read_bytes()
            if path.name in ("config", "config.toml") and re.search(rb"\b(?:include|build-dir)[\"']?\s*=", contents):
                raise ValueError("Cargo config includes and custom build-dir are not supported")
            record.append((str(path), hashlib.sha256(contents).hexdigest()))
    return hashlib.sha256(json.dumps(record, sort_keys=True).encode()).hexdigest()


def clean_git(checkout, env):
    if git(checkout, env, "status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("the checkout has tracked edits or untracked files")


def private_slot(path):
    # Do not accept a symlink as the slot or permit another user to change it.
    path = path.expanduser().absolute()
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("the slot must be a private, owned directory (mode 0700)")
    return path.resolve()


def require_space(path, gib):
    if shutil.disk_usage(path).free < gib * 2**30:
        raise ValueError(f"{path} does not have the required {gib} GiB free")


def verify_target(checkout, env, min_free_gib):
    rust = checkout / "codex-rs"
    metadata = json.loads(output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        rust, env,
    ))
    target = Path(metadata["target_directory"]).resolve()
    digest = hashlib.sha256(str((rust / "Cargo.toml").resolve()).encode()).hexdigest()
    netcup_target = Path(env["HOME"]).resolve() / ".cache/rust/targets" / digest
    if target.is_relative_to(checkout):
        relative = target.relative_to(checkout).as_posix() + "/"
        ignored = subprocess.run(
            ["git", "check-ignore", "--quiet", "--", relative], cwd=checkout, env=env
        ).returncode == 0
        if not ignored or git(checkout, env, "ls-files", "--", relative):
            raise ValueError(f"Cargo target inside the checkout must be Git-ignored: {target}")
    elif target != netcup_target:
        raise ValueError(f"Cargo target is not isolated to this builder: {target}")
    existing = next(p for p in (target, *target.parents) if p.exists())
    require_space(existing, min_free_gib)


def validate(source, slot, selectors, environment_id, min_free_gib, env):
    source = Path(git(source, env, "rev-parse", "--show-toplevel")).resolve()
    repo = Path(git(source, env, "rev-parse", "--path-format=absolute", "--git-common-dir")).resolve()
    clean_git(source, env)
    revision = git(source, env, "rev-parse", "HEAD^{commit}")
    if slot == source or slot.is_relative_to(source) or source.is_relative_to(slot):
        raise ValueError("use a slot outside the source checkout")
    checkout = slot / "checkout"
    owner = slot / "owner"
    stamp = slot / "compatibility"
    lock_fd = os.open(slot / "lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(lock_fd, "rb+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        require_space(slot, min_free_gib)
        if not owner.exists():
            if checkout.exists():
                raise ValueError("refusing to adopt an existing checkout")
            owner.write_text(str(repo) + "\n")
        if owner.read_text().rstrip("\n") != str(repo):
            raise ValueError("the slot belongs to another Git repository")
        if not checkout.exists():
            git(source, env, "worktree", "add", "--quiet", "--detach", str(checkout), revision)
        if checkout.is_symlink() or Path(git(
            checkout, env, "rev-parse", "--show-toplevel"
        )).resolve() != checkout or Path(git(
            checkout, env, "rev-parse", "--path-format=absolute", "--git-common-dir"
        )).resolve() != repo:
            raise ValueError("the slot's checkout is not a worktree of this repository")
        # Never clean/reset another job's edits or switch a named branch.
        if git(checkout, env, "rev-parse", "--abbrev-ref", "HEAD") != "HEAD":
            raise ValueError("the builder checkout is not detached")
        clean_git(checkout, env)
        git(checkout, env, "switch", "--quiet", "--detach", revision)
        identity = compatibility(repo, checkout, env, environment_id)
        if stamp.exists() and stamp.read_text().strip() != identity:
            raise ValueError("the slot's build inputs changed; use a new slot for this environment")
        verify_target(checkout, env, min_free_gib)
        if not stamp.exists():
            stamp.write_text(identity + "\n")
        print(f"Validating {revision} in {checkout} (dev-small)", flush=True)
        return subprocess.run(
            ["just", "test-native", "--profile", "dev-small", *selectors],
            cwd=checkout, env=env, pass_fds=(lock.fileno(),),
        ).returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--slot", type=Path, required=True)
    parser.add_argument("--environment-id", required=True,
                        help="your host dependency revision (bump after linker/sysroot/native dependency changes)")
    parser.add_argument("--min-free-gib", type=int, default=70)
    for name in ("lib", "bin", "integration"):
        parser.add_argument(f"--{name}-test", action="append", default=[])
    args = parser.parse_args()
    selectors = []
    for kind in ("lib", "bin", "integration"):
        for value in getattr(args, kind + "_test"):
            if not SELECTOR.fullmatch(value):
                parser.error(f"invalid --{kind}-test selector: {value!r}")
            selectors.extend((f"--{kind}-test", value))
    if not selectors:
        parser.error("select at least one staged native test")
    if args.min_free_gib < 1:
        parser.error("--min-free-gib must be positive")
    # An opt-in reproducible job uses host defaults, not the calling shell's
    # instrumentation, compiler overrides, session state, or credentials.
    keys = ("HOME", "PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "RUSTUP_HOME",
            "CARGO_HOME", "SSL_CERT_FILE", "SSL_CERT_DIR")
    env = {key: os.environ[key] for key in keys if key in os.environ}
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    try:
        return validate(Path.cwd(), private_slot(args.slot), selectors, args.environment_id,
                        args.min_free_gib, env)
    except BlockingIOError:
        print("Native validation slot is busy. Retry later or use independent just test-native.", file=sys.stderr)
        return 75
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"Native validation refused: {error}. Use independent just test-native.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
