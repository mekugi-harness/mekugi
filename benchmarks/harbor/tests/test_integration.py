"""Offline tests: synthetic credentials only, and the real Harbor Docker lifecycle."""
import asyncio
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, patch

from mekugi_harbor import agent
from mekugi_harbor.agent import subscription_file
from mekugi_harbor.bundle import inspect_bundle, FILES
from mekugi_harbor.cli import task_filter

ROOT = Path(__file__).parent
SID = "00000000-0000-4000-8000-000000000001"
STAMP = "2026-01-01T00:00:00.000Z"


def record(kind, payload):
    return json.dumps({"timestamp": STAMP, "type": kind, "payload": payload})


def fixture_bundle(path):
    usage = {"input_tokens": 1000, "cached_input_tokens": 800, "cache_write_input_tokens": 0,
             "output_tokens": 100, "reasoning_output_tokens": 25, "total_tokens": 1100}
    rollout = "\n".join([
        record("session_meta", {"id": SID, "cli_version": "0.173.0", "cwd": "/work", "source": "exec"}),
        record("turn_context", {"model": "gpt-6.2-sol", "turn_id": SID}),
        record("response_item", {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Write hello."}]}),
        record("response_item", {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Done."}]}),
        record("event_msg", {"type": "token_count", "info": {"last_token_usage": usage, "total_token_usage": usage}}),
        record("event_msg", {"type": "task_complete", "turn_id": SID}),
    ])
    stub = """#!/bin/sh
set -eu
if [ "${1:-}" = --help ]; then exit 0; fi
test "$1 $2 $3" = "codex headless --yolo"
test "$4 $5" = "-m gpt-6.2-sol"
test -z "${OPENAI_API_KEY:-}${CODEX_API_KEY:-}${OPENAI_BASE_URL:-}"
test "$(stat -c %a "$CODEX_HOME/auth.json")" = 600
grep -q 'forced_login_method = "chatgpt"' "$CODEX_HOME/config.toml"
grep -q 'Write the word hello' /dev/stdin
printf 'hello\\n' > /work/answer.txt
mkdir -p "$CODEX_HOME/sessions/2026/01/01"
cat > "$CODEX_HOME/sessions/2026/01/01/rollout-2026-01-01T00-00-00-""" + SID + """.jsonl" <<'ROLLOUT'
""" + rollout + """
ROLLOUT
"""
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        for name, body in {
            "mekugi": stub,
            "mekugi-app-server": "#!/bin/sh\necho 'mekugi-app-server 0.173.0'\n",
            "codex-code-mode-host": "#!/bin/sh\nexit 0\n",
            "mekugi-models.json": "{}\n",
        }.items():
            f = stage / name
            f.write_text(body)
            f.chmod(0o644 if name.endswith(".json") else 0o755)
        files = {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in stage.iterdir()}
        (stage / "manifest.json").write_text(json.dumps({
            "schema": 1, "architecture": platform.machine(), "source_revision": None,
            "original_sha256": files, "files": files,
        }))
        with tarfile.open(path, "w:gz") as a:
            for f in stage.iterdir():
                a.add(f, arcname=f.name)


def test_headless_command(tmp_path, monkeypatch):
    login = tmp_path / "login.json"
    login.write_text('{"auth_mode":"chatgpt","tokens":{}}')
    login.chmod(0o600)
    bundle = tmp_path / "runtime.tar.gz"
    fixture_bundle(bundle)
    prompt = "  Literal '$HOME' and $(false)\nsecond line\n"
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(agent, "REMOTE_HOME", ".")
    monkeypatch.setattr(agent, "REMOTE_PROMPT", "instruction.txt")
    monkeypatch.setattr(agent, "REMOTE_RUNTIME", ".")

    # Run the adapter's launch shell locally. Mock Docker and privileged operations.
    recorder = tmp_path / "mekugi"
    recorder.write_text(r"""#!/bin/sh
set -eu
test -z "${OPENAI_API_KEY:-}${CODEX_API_KEY:-}${OPENAI_BASE_URL:-}${OPENAI_API_BASE:-}"
printf '%s\0' "$@" > args
cat > prompt
""")
    recorder.chmod(0o755)

    def launch(command, env):
        overrides = dict.fromkeys(
            ("OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE"), "fixture"
        )
        result = subprocess.run(["sh", "-c", command], env={**os.environ, **env, **overrides})
        return SimpleNamespace(return_code=result.returncode)

    environment = Mock(spec=agent.DockerEnvironment, default_user=None)
    environment.upload_file.side_effect = shutil.copyfile
    environment.exec.side_effect = launch
    with patch.dict(os.environ, {"HOME": str(tmp_path), "PATH": os.defpath,
                                 "LITELLM_LOCAL_MODEL_COST_MAP": "True"}, clear=True):
        runner = agent.MekugiAgent(
            model_name="openai/gpt-6.2-sol", logs_dir=tmp_path, environment_logs_dir=tmp_path,
            login_file=str(login), runtime_bundle=str(bundle),
        )
        runner._ensure_agent_owned_dir = AsyncMock(return_value=("0", "0"))
        runner.exec_as_root = AsyncMock()
        runner.exec_as_agent = AsyncMock()
        asyncio.run(runner.run(prompt, environment, agent.AgentContext()))

    args = Path("args").read_text().removesuffix("\0").split("\0")
    assert args == ["codex", "headless", "--yolo", "-m", "gpt-6.2-sol",
                    "-c", 'model_reasoning_effort="max"']
    assert Path("prompt").read_text() == prompt

    # Replay those exact arguments through the checkout's client. Stop at initialize.
    client = tmp_path / "client"
    subprocess.run(["go", "build", "-trimpath", "-o", client,
                    "./mekugi-tui/apps/mekugi/cmd/mekugi"], cwd=ROOT.parents[2], check=True)
    server = tmp_path / "mekugi-app-server"
    server.write_text(r"""#!/bin/sh
printf '%s\n' "$@" > server-args
read -r request
printf '%s\n' "$request" > request.json
""")
    server.chmod(0o755)
    subprocess.run([client, *args], input=prompt, text=True, timeout=15,
                   env={"PATH": str(tmp_path), "HOME": str(tmp_path), "CODEX_HOME": str(tmp_path)})
    assert json.loads(Path("request.json").read_text())["method"] == "initialize"
    native = Path("server-args").read_text().splitlines()
    config = {value for flag, value in zip(native, native[1:]) if flag == "-c"}
    assert {'model="gpt-6.2-sol"', 'model_reasoning_effort="max"',
            'approval_policy="never"', 'sandbox_mode="danger-full-access"'} <= config


def test_linux_bundle(tmp_path):
    runtime = tmp_path / "go root" / "bin"
    runtime.mkdir(parents=True)
    binaries = ["mekugi", "mekugi-app-server", "codex-code-mode-host"]
    for binary in binaries:
        shutil.copy("/usr/bin/printf", runtime / binary)
    (runtime / "mekugi-models.json").write_text("{}\n")
    originals = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in runtime.iterdir()}
    (runtime / "unrelated").touch()

    # Exercise the installed entry point and just's default output under a disposable HOME.
    cache = tmp_path / ".cache/mekugi-harbor"
    (cache / "venv/bin").mkdir(parents=True)
    (cache / "venv/bin/mekugi-harbor").symlink_to(Path(sys.executable).with_name("mekugi-harbor"))
    env = dict(os.environ, HOME=str(tmp_path), GOBIN=str(runtime))
    command = ["just", "harbor-bundle", "--source-revision", "fixture"]
    subprocess.run(command, env=env, check=True)
    bundle = cache / "runtime.tar.gz"
    manifest = inspect_bundle(bundle)
    assert manifest["source_revision"] == "fixture"
    assert manifest["original_sha256"] == originals
    assert "lib/libc.so.6" in manifest["files"]
    with tarfile.open(bundle) as archive:
        archive.extractall(tmp_path / "stage", filter="data")
    for binary in binaries:
        path = tmp_path / "stage" / binary
        assert os.access(path, os.X_OK)
        loader = subprocess.check_output(["patchelf", "--print-interpreter", path], text=True).strip()
        rpath = subprocess.check_output(["patchelf", "--print-rpath", path], text=True).strip()
        assert rpath == "/installed-agent/mekugi-runtime/lib"
        assert loader == f"{rpath}/{Path(loader).name}"
        assert f"lib/{Path(loader).name}" in manifest["files"]

    # With GOBIN unset, the wrapper must find the same directory via the first GOPATH.
    env.pop("GOBIN")
    env["GOPATH"] = f"{runtime.parent}:{tmp_path}/other"
    (runtime / "codex-code-mode-host").unlink()
    result = subprocess.run(command, env=env, capture_output=True, text=True)
    assert result.returncode != 0
    assert "codex-code-mode-host" in result.stderr
    assert inspect_bundle(bundle) == manifest


class AdapterTests(unittest.TestCase):
    def test_pinned_dataset_task_filter(self):
        self.assertEqual(task_filter("telecom-entity-resolution"), "terminal-bench/telecom-entity-resolution")
        self.assertEqual(task_filter("terminal-bench/telecom-entity-resolution"), "terminal-bench/telecom-entity-resolution")

    def test_auth_validation(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "login.json"
            p.write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {}}))
            p.chmod(0o600)
            self.assertEqual(subscription_file(p), p)
            p.chmod(0o644)
            with self.assertRaises(ValueError):
                subscription_file(p)
            p.chmod(0o600)
            p.write_text('{"auth_mode":"apikey","OPENAI_API_KEY":"fake"}')
            with self.assertRaises(ValueError):
                subscription_file(p)

    def test_bundle_integrity(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "runtime.tar.gz"
            fixture_bundle(p)
            self.assertEqual(set(inspect_bundle(p)["files"]), set(FILES))

    @unittest.skipUnless(os.environ.get("MEKUGI_HARBOR_DOCKER_TEST") == "1", "opt-in Docker lifecycle test")
    def test_harbor_docker(self):
        with tempfile.TemporaryDirectory(prefix="mekugi-harbor-smoke-") as tmp:
            root = Path(tmp)
            login = root / "auth.json"
            login.write_text('{"auth_mode":"chatgpt","tokens":{"fixture":"not-a-real-credential"}}')
            login.chmod(0o600)
            bundle = root / "runtime.tar.gz"
            fixture_bundle(bundle)
            env = os.environ.copy()
            for key in ("OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE",
                        "CODEX_AUTH_JSON_PATH", "CODEX_FORCE_AUTH_JSON"):
                env.pop(key, None)
            env.update(MEKUGI_HARBOR_AUTH_FILE=str(login), MEKUGI_HARBOR_BUNDLE=str(bundle),
                       LITELLM_LOCAL_MODEL_COST_MAP="True")
            jobs = root / "jobs"
            subprocess.run(
                [str(Path(sys.executable).with_name("harbor")), "run", "-p", str(ROOT / "smoke-task"),
                 "-e", "docker", "-a", "mekugi_harbor.agent:MekugiAgent", "-m", "openai/gpt-6.2-sol",
                 "--ak", "reasoning_effort=max", "-n", "1", "-k", "1", "-r", "0",
                 "--job-name", "offline-smoke", "--jobs-dir", str(jobs)],
                env=env, check=True, timeout=180,
            )
            job = jobs / "offline-smoke"
            trials = [json.loads(p.read_text()) for p in job.glob("*/result.json")]
            self.assertEqual(len(trials), 1)
            t = trials[0]
            self.assertIsNone(t.get("exception_info"))
            self.assertEqual(t["verifier_result"]["rewards"]["reward"], 1)
            usage = t["agent_result"]
            self.assertEqual(usage["n_input_tokens"], 1000)
            self.assertEqual(usage["n_cache_tokens"], 800)
            self.assertEqual(usage["n_output_tokens"], 100)
            self.assertEqual(usage["metadata"]["billing_mode"], "chatgpt_subscription")
            for p in job.rglob("*"):
                if p.is_file():
                    self.assertNotIn(b"not-a-real-credential", p.read_bytes(), str(p))
