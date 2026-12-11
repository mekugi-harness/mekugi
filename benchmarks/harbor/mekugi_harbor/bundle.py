"""Freeze an installed, trusted Linux runtime without modifying task system libraries."""
from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

REMOTE_RUNTIME = "/installed-agent/mekugi-runtime"
BINARIES = ("mekugi", "mekugi-app-server", "codex-code-mode-host")
FILES = (*BINARIES, "mekugi-models.json")


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def command(*args: str) -> str:
    return subprocess.check_output(args, text=True, stderr=subprocess.STDOUT).strip()


def build_bundle(source: Path, destination: Path, source_revision: str | None = None) -> None:
    if platform.system() != "Linux":
        raise ValueError("Bundle an installed runtime on Linux with the target task architecture.")
    source = source.expanduser().resolve()
    for name in FILES:
        if not (source / name).is_file():
            raise FileNotFoundError(f"Missing runtime artifact: {source / name}")
    patchelf = shutil.which("patchelf") or str(Path(sys.executable).with_name("patchelf"))
    if not Path(patchelf).is_file():
        raise RuntimeError("Install the bundle extra (patchelf) before packaging.")
    destination = destination.expanduser().resolve()
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        lib = stage / "lib"
        lib.mkdir()
        originals = {}
        # The input must be our own installed release, not arbitrary task executables.
        for name in FILES:
            origin = source / name
            originals[name] = sha256(origin)
            shutil.copyfile(origin, stage / name)
            (stage / name).chmod(0o644 if name.endswith(".json") else 0o755)
            if name not in BINARIES:
                continue
            interpreter = Path(command(patchelf, "--print-interpreter", str(origin)))
            if not interpreter.is_absolute() or not interpreter.is_file():
                raise RuntimeError(f"Missing ELF loader for {name}")
            libraries = {interpreter.name: interpreter}
            for line in command("ldd", str(origin)).splitlines():
                if "not found" in line:
                    raise RuntimeError(f"Missing native dependency for {name}")
                match = re.match(r"\s*(\S+)\s+=>\s+(/\S+)\s+\(", line)
                if match:
                    libraries[match[1]] = Path(match[2])
            for soname, path in libraries.items():
                target = lib / soname
                if target.exists() and sha256(target) != sha256(path):
                    raise RuntimeError(f"Incompatible shared-library dependency: {soname}")
                if not target.exists():
                    shutil.copyfile(path, target)
                    target.chmod(0o755)
            # Avoid exporting LD_LIBRARY_PATH to the task's commands. Only our binaries
            # use this private loader and library search path.
            command(patchelf, "--set-interpreter", f"{REMOTE_RUNTIME}/lib/{interpreter.name}",
                    "--force-rpath", "--set-rpath", f"{REMOTE_RUNTIME}/lib", str(stage / name))
        manifest = {
            "schema": 1,
            "architecture": platform.machine(),
            "source_revision": source_revision,
            "original_sha256": originals,
            "files": {p.relative_to(stage).as_posix(): sha256(p)
                      for p in sorted(stage.rglob("*")) if p.is_file()},
        }
        (stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        (stage / "manifest.json").chmod(0o644)
        # Atomic publication: never leave a partial bundle at the requested path.
        fd, tmp = tempfile.mkstemp(dir=destination.parent, prefix=".mekugi-bundle-")
        os.close(fd)
        try:
            with tarfile.open(tmp, "w:gz", compresslevel=3) as archive:
                for p in sorted(stage.rglob("*")):
                    archive.add(p, arcname=p.relative_to(stage).as_posix(), recursive=False)
            os.replace(tmp, destination)
        finally:
            Path(tmp).unlink(missing_ok=True)


def inspect_bundle(path: Path) -> dict:
    """Validate flat runtime files, private libraries and every member's digest."""
    with tarfile.open(path, "r:gz") as archive:
        members = archive.getmembers()
        names = [m.name for m in members]
        if len(set(names)) != len(names):
            raise ValueError("Duplicate bundle member")
        for m in members:
            if m.name == "lib" and m.isdir():
                continue
            if not m.isfile() or not (m.name in (*FILES, "manifest.json")
                                       or re.fullmatch(r"lib/[A-Za-z0-9_.+-]+", m.name)):
                raise ValueError(f"Unexpected bundle member: {m.name}")
        manifest_file = archive.extractfile("manifest.json")
        if manifest_file is None:
            raise ValueError("Missing runtime manifest")
        manifest = json.load(manifest_file)
        if manifest.get("schema") != 1 or manifest.get("architecture") not in {"x86_64", "aarch64"}:
            raise ValueError("Unsupported runtime manifest")
        declared = manifest["files"]
        if set(declared) != set(names) - {"lib", "manifest.json"} or not set(FILES) <= set(declared):
            raise ValueError("Incomplete bundle manifest")
        for name, digest in declared.items():
            f = archive.extractfile(name)
            if f is None or hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError(f"Runtime checksum mismatch: {name}")
        return manifest
