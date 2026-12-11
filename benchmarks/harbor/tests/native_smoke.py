#!/usr/bin/env python3
"""Exercise the actual pinned runtime against a localhost-only mock provider.

Run in a disposable container with --network none. No real account or key.
"""
import http.server
import json
import os
from pathlib import Path
import subprocess
import threading
import tempfile

RUNTIME = Path("/installed-agent/mekugi-runtime")

class Provider(http.server.BaseHTTPRequestHandler):
    requests = 0

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.path.endswith("/responses"), self.path
        type(self).requests += 1
        n = type(self).requests
        rid = f"resp_fixture_{n}"
        if n == 1:
            item = {"type": "custom_tool_call", "call_id": "fixture_write",
                    "namespace": "functions", "name": "exec",
                    "input": "await fs.writeFile('answer.txt', 'hello'); text('written');"}
        else:
            item = {"type": "message", "role": "assistant", "id": f"msg_{n}",
                    "content": [{"type": "output_text", "text": "Done."}]}
        events = [
            {"type": "response.created", "response": {"id": rid}},
            {"type": "response.output_item.done", "item": item},
            {"type": "response.completed", "response": {"id": rid, "usage": {
                "input_tokens": 1000, "input_tokens_details": {"cached_tokens": 800},
                "output_tokens": 100, "output_tokens_details": {"reasoning_tokens": 25},
                "total_tokens": 1100}}},
        ]
        data = "".join("data: " + json.dumps(event) + "\n\n" for event in events).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    home = root / "codex"
    home.mkdir()
    work = root / "work"
    work.mkdir()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    port = server.server_address[1]
    (home / "fixture.config.toml").write_text(f"""
model = "gpt-6.2-sol"
model_provider = "fixture"
model_reasoning_effort = "max"
web_search = "disabled"

[model_providers.fixture]
name = "Offline fixture"
base_url = "http://127.0.0.1:{port}/v1"
wire_api = "responses"
env_key = "FIXTURE_API_KEY"
requires_openai_auth = false
supports_websockets = false
""")
    env = os.environ.copy()
    for key in ("OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL", "OPENAI_API_BASE"):
        env.pop(key, None)
    env.update(CODEX_HOME=str(home), HOME=str(root), FIXTURE_API_KEY="fixture-only",
               PATH=str(RUNTIME) + ":" + env["PATH"])
    try:
        completed = subprocess.run(
            [str(RUNTIME / "mekugi"), "headless", "--yolo", "-p", "fixture", "-m",
             "gpt-6.2-sol", "-c", 'model_reasoning_effort="max"'],
            input="Write hello to answer.txt.\n", text=True, capture_output=True,
            cwd=work, env=env, timeout=60,
        )
        if completed.returncode != 0:
            print("Native stderr:", completed.stderr[-2500:])
            print("Native stdout tail:", completed.stdout[-2500:])
            raise SystemExit(completed.returncode)
        assert (work / "answer.txt").read_text() == "hello", "native tool write missing"
        files = list((home / "sessions").rglob("*.jsonl"))
        assert files, "no native rollout"
        assert Provider.requests >= 2
        print(f"Native offline smoke passed: {Provider.requests} mock requests, actual Code Mode write, {len(files)} rollout(s)")
    finally:
        server.shutdown()
