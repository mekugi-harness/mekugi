"""Local packaging and benchmark launcher. Never read or echo credential values."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from .bundle import build_bundle, inspect_bundle, sha256
from .agent import subscription_file
from .local import require_local_docker

DATASETS = {
    "cpu": "terminal-bench/terminal-bench-cpu-only@4.1.0",
    "full": "terminal-bench/terminal-bench@4.1.0",
}


def task_filter(name: str) -> str:
    return name if "/" in name else "terminal-bench/" + name


def main() -> None:
    parser = argparse.ArgumentParser(prog="mekugi-harbor")
    sub = parser.add_subparsers(dest="command", required=True)
    bundle = sub.add_parser("bundle")
    bundle.add_argument("--runtime-dir", type=Path, default=Path.home() / ".local/bin")
    bundle.add_argument("--output", type=Path, required=True)
    bundle.add_argument("--source-revision", help="Only supply a verified build revision.")
    run = sub.add_parser("run")
    run.add_argument("--bundle", type=Path)
    run.add_argument("--login-file", type=Path, required=True)
    run.add_argument("--model", default="gpt-6.2-sol")
    run.add_argument("--dataset", choices=DATASETS, default="cpu")
    run.add_argument("--effort", default="max", choices=["low", "medium", "high", "xhigh", "max"])
    selection = run.add_mutually_exclusive_group(required=True)
    selection.add_argument("--task", help="Exact task name.")
    selection.add_argument("--all", action="store_true", help="Explicitly select the entire selected dataset.")
    run.add_argument("--agent", choices=["mekugi", "codex"], default="mekugi")
    run.add_argument("--stock-version", default="0.173.0", help="Pinned stock Codex baseline version.")

    run.add_argument("--attempts", type=int, default=1)
    run.add_argument("--job-name", required=True)
    run.add_argument("--jobs-dir", type=Path, default=Path.home() / ".local/state/mekugi-harbor/jobs")
    run.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    if args.command == "bundle":
        build_bundle(args.runtime_dir, args.output, args.source_revision)
        inspect_bundle(args.output)
        print(f"Runtime bundle: {args.output}\nSHA-256: {sha256(args.output)}")
        return
    if args.attempts < 1:
        parser.error("--attempts must be positive")
    login = subscription_file(args.login_file)
    if args.agent == "mekugi" and not args.bundle:
        parser.error("--bundle is required for Mekugi")
    runtime = args.bundle.expanduser().resolve(strict=True) if args.bundle else None
    if runtime:
        inspect_bundle(runtime)
    require_local_docker()
    args.jobs_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    env = os.environ.copy()
    for key in ("OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE", "CODEX_FORCE_AUTH_JSON"):
        env.pop(key, None)
    env["LITELLM_LOCAL_MODEL_COST_MAP"] = "True"
    env["MEKUGI_HARBOR_AUTH_FILE"] = str(login)
    env["CODEX_AUTH_JSON_PATH"] = str(login)
    if runtime:
        env["MEKUGI_HARBOR_BUNDLE"] = str(runtime)
    agent = "mekugi_harbor.agent:MekugiAgent" if args.agent == "mekugi" else "codex"
    # No secret values on argv; no automatic API fallback, retries or upload.
    command = [
        str(Path(sys.executable).with_name("harbor")), "run", "-d", DATASETS[args.dataset],
        "-e", "docker", "-a", agent,
        "-m", "openai/" + args.model, "--ak", "reasoning_effort=" + args.effort,
        "--ak", "web_search=disabled",
        "--allow-agent-host", "chatgpt.com",
        "--allow-agent-host", "auth.openai.com",
        "--allow-agent-host", "api.openai.com",
        "-n", "1", "-k", str(args.attempts), "-r", "0",
        "--job-name", args.job_name, "--jobs-dir", str(args.jobs_dir),
    ]
    if args.agent == "codex":
        command += ["--ak", "version=" + args.stock_version]
    if args.task:
        command += ["--include-task-name", task_filter(args.task)]
    if args.dry_run:
        command += ["--dry-run"]
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mekugi-harbor-limit-") as directory:
        env["MEKUGI_HARBOR_LIMIT_MARKER"] = str(Path(directory) / "limit-reached")
        raise SystemExit(subprocess.call(command, env=env))


if __name__ == "__main__":
    main()
