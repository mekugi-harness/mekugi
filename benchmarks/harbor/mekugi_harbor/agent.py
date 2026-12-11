"""Harbor 0.28 adapter: native Mekugi execution and Codex-compatible rollout accounting."""
from __future__ import annotations

import asyncio
import json
import os
import shlex
import stat
from functools import lru_cache
from pathlib import Path, PurePosixPath
from typing import Any

from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import ApiUsageLimitError, NonZeroAgentExitCodeError
from harbor.agents.installed.codex import Codex, CodexOptions
from harbor.environments.docker.docker import DockerEnvironment
from harbor.models.agent.context import AgentContext
from pydantic import Field

from .bundle import REMOTE_RUNTIME, inspect_bundle, sha256
from .local import require_local_docker

REMOTE_HOME = "/installed-agent/mekugi-home"
REMOTE_PROMPT = "/installed-agent/mekugi-home/instruction.txt"


def subscription_file(path: str | Path | None) -> Path:
    if not path:
        raise ValueError("Set MEKUGI_HARBOR_AUTH_FILE to an explicitly authorized native ChatGPT login file.")
    p = Path(path).expanduser().resolve(strict=True)
    if not p.is_file() or stat.S_IMODE(p.stat().st_mode) & 0o077:
        raise ValueError("Subscription login must be a private regular file (chmod 600).")
    # Inspect the mode, never emit credential values or file contents.
    try:
        data = json.loads(p.read_text())
    except (OSError, ValueError):
        raise ValueError("Cannot read the native login file.") from None
    if not isinstance(data, dict) or data.get("OPENAI_API_KEY") or (
        data.get("auth_mode") != "chatgpt"
        and not (data.get("auth_mode") is None and isinstance(data.get("tokens"), dict))
    ) or not isinstance(data.get("tokens"), dict):
        raise ValueError("Expected a native ChatGPT login, not an API key or external token.")
    return p


@lru_cache(maxsize=4)
def _bundle_identity(path: str, size: int, modified: int) -> tuple[dict, str]:
    p = Path(path)
    return inspect_bundle(p), sha256(p)


class MekugiOptions(CodexOptions):
    runtime_bundle: str | None = Field(default=None, description="Pinned local runtime archive.")
    login_file: str | None = Field(default=None, description="Explicit local ChatGPT login file path.")


class MekugiAgent(Codex):
    """Reuse Harbor's native Codex trajectory converter, not its CLI launcher."""

    capabilities = AgentCapabilities(
        reasoning_effort=True, native_web_tools=True, atif=True,
        skills=True, mcp_servers=True, mcp_http_headers=True,
    )
    options_model = MekugiOptions
    options: MekugiOptions
    _REMOTE_CODEX_HOME = PurePosixPath(REMOTE_HOME)

    @staticmethod
    def name() -> str:
        return "mekugi"

    @classmethod
    def check_model_credentials(cls, connection, *, kwargs, env, explicit_env=None):
        subscription_file(kwargs.get("login_file") or env.get("MEKUGI_HARBOR_AUTH_FILE"))

    def __init__(self, *args: Any, **kwargs: Any):
        super().__init__(*args, **kwargs)
        if self.config_source or self.options.dangerously_bypass_hook_trust:
            raise ValueError("This adapter uses a clean setup and does not import host configuration or bypass hook trust.")
        if self.options.skip_install or self.options.version or self.options.prompt_template_path:
            raise ValueError("Use the pinned bundle, without skip-install, version overrides or prompt templates.")
        if self._base_url or self._get_env("OPENAI_BASE_URL", "OPENAI_API_BASE") or self._model_api_key_name:
            raise ValueError("Subscription mode does not accept a custom API endpoint or API key.")
        if not self.model_name or ("/" in self.model_name and not self.model_name.startswith("openai/")):
            raise ValueError("Subscription mode requires an OpenAI model.")
        self.login_path = subscription_file(self.options.login_file or self._get_env("MEKUGI_HARBOR_AUTH_FILE"))
        bundle = self.options.runtime_bundle or self._get_env("MEKUGI_HARBOR_BUNDLE")
        if not bundle:
            raise ValueError("Set MEKUGI_HARBOR_BUNDLE to a pinned runtime archive.")
        self.bundle_path = Path(bundle).expanduser().resolve(strict=True)
        s = self.bundle_path.stat()
        self.manifest, self.bundle_sha = _bundle_identity(str(self.bundle_path), s.st_size, s.st_mtime_ns)
        self._version = self.bundle_sha
        self.reasoning_effort = self.options.reasoning_effort or "max"
        marker = os.environ.get("MEKUGI_HARBOR_LIMIT_MARKER")
        self.limit_marker = Path(marker) if marker else None

    def get_version_command(self) -> str:
        return f"{REMOTE_RUNTIME}/mekugi-app-server --version"

    async def install(self, environment) -> None:
        # Keep login credentials on the user's own infrastructure. No remote sandboxes.
        if not isinstance(environment, DockerEnvironment):
            raise ValueError("Subscription integration is limited to local Docker task environments.")
        require_local_docker()
        await self.exec_as_root(environment, f"mkdir -p {REMOTE_RUNTIME}")
        remote_bundle = "/installed-agent/mekugi-runtime.tar.gz"
        await environment.upload_file(self.bundle_path, remote_bundle)
        await self.exec_as_root(
            environment,
            f"set -eu; test \"$(uname -m)\" = {shlex.quote(self.manifest['architecture'])}; "
            f"echo '{self.bundle_sha}  {remote_bundle}' | sha256sum -c -; "
            f"tar -xzf {remote_bundle} --no-same-owner -C {REMOTE_RUNTIME}; "
            f"rm -f {remote_bundle}; chmod -R a+rX {REMOTE_RUNTIME}; "
            f"{REMOTE_RUNTIME}/mekugi-app-server --version; {REMOTE_RUNTIME}/mekugi --help >/dev/null",
        )

    @property
    def remote_session_logs_dir(self) -> PurePosixPath:
        return self.environment_logs_dir / "sessions"

    async def run(self, instruction, environment, context: AgentContext) -> None:
        if not isinstance(environment, DockerEnvironment):
            raise ValueError("Subscription credentials must remain in a local Docker environment.")
        if self.limit_marker and self.limit_marker.exists():
            raise ApiUsageLimitError("Previous trial reached the subscription limit; no new inference.")
        # Verify the credential again immediately before use; don't copy the user's home/config.
        login = subscription_file(self.login_path)
        uid, gid = await self._ensure_agent_owned_dir(environment, PurePosixPath(REMOTE_HOME))
        log = shlex.quote(self.environment_logs_dir.as_posix())
        model = self._resolved_model_name()
        config = self._build_effective_config(None)
        config.update({
            "model": model,
            "model_reasoning_effort": self.reasoning_effort,
            "forced_login_method": "chatgpt",
            "cli_auth_credentials_store": "file",
            "approval_policy": "never",
            "sandbox_mode": "danger-full-access",
            "web_search": "disabled" if self._web_tools_disabled_by_policy or self.options.disable_web_search
                         else (self.options.web_search or "disabled"),
        })
        env = {
            "CODEX_HOME": REMOTE_HOME,
            "OPENAI_API_KEY": "",
            "CODEX_API_KEY": "",
            "OPENAI_BASE_URL": "",
            "OPENAI_API_BASE": "",
            **self.mcp_header_env.env,
        }
        try:
            await self._upload_effective_config(environment, config, f"{REMOTE_HOME}/config.toml")
            await self._upload_config_text(environment, content=instruction,
                                           remote_path=REMOTE_PROMPT, filename="instruction.txt")
            await environment.upload_file(login, f"{REMOTE_HOME}/auth.json")
            await self.exec_as_root(environment,
                f"chown {uid}:{gid} {REMOTE_HOME}/auth.json {REMOTE_HOME}/config.toml {REMOTE_PROMPT}; "
                f"chmod 600 {REMOTE_HOME}/auth.json {REMOTE_HOME}/config.toml {REMOTE_PROMPT}")
            skills_command = self._build_register_skills_command()
            if skills_command:
                await self.exec_as_agent(environment, skills_command, env=env)
            # Shell assignments win over the environment injected by Harbor. No key fallback,
            # no external provider and no custom endpoint. Preserve the task's working directory.
            launch = (
                f"umask 077; mkdir -p {log}; "
                f"export PATH={REMOTE_RUNTIME}:\"$PATH\"; "
                f"unset OPENAI_API_KEY CODEX_API_KEY OPENAI_BASE_URL OPENAI_API_BASE; "
                f"{REMOTE_RUNTIME}/mekugi codex headless --yolo "
                f"-m {shlex.quote(model)} -c {shlex.quote('model_reasoning_effort=' + json.dumps(self.reasoning_effort))} "
                f"<{REMOTE_PROMPT} >{log}/mekugi.jsonl 2>{log}/mekugi.stderr; "
                "status=$?; "
                f"if [ \"$status\" -ne 0 ] && grep -Eqi "
                "'subscription_sharing_usage_limit_exceeded|usage limit|rate limit|insufficient_quota' "
                f"{log}/mekugi.stderr; then exit 75; fi; exit \"$status\""
            )
            result = await environment.exec(command=launch, env=env)
            if result.return_code == 75:
                if self.limit_marker:
                    self.limit_marker.touch(mode=0o600)
                raise ApiUsageLimitError("Subscription usage or rate limit reached; no API fallback.")
            if result.return_code:
                raise NonZeroAgentExitCodeError(
                    f"Mekugi exited {result.return_code}; inspect private agent logs.")
        finally:
            try:
                async with asyncio.timeout(30):
                    await self.exec_as_agent(environment,
                        f"if [ -d {REMOTE_HOME}/sessions ]; then "
                        f"mkdir -p {log}; cp -R {REMOTE_HOME}/sessions {log}/sessions; fi")
            finally:
                # Credentials are never in the log directory, bundle, or host result metadata.
                async with asyncio.timeout(30):
                    await self.exec_as_root(environment, f"rm -rf {REMOTE_HOME}")

    def convert_trajectory(self, logs_dir):
        trajectory = super().convert_trajectory(logs_dir)
        def rename(t):
            t.agent.name = "mekugi"
            t.agent.extra = {**(t.agent.extra or {}), "native_version": t.agent.version}
            t.agent.version = self.bundle_sha
            for child in t.subagent_trajectories or []:
                rename(child)
        if trajectory is not None:
            rename(trajectory)
        return trajectory

    def populate_context_post_run(self, context: AgentContext) -> None:
        super().populate_context_post_run(context)
        context.metadata = {
            **(context.metadata or {}),
            "billing_mode": "chatgpt_subscription",
            "cost_semantics": "API-equivalent estimate from Harbor/LiteLLM; not subscription charges",
            "runtime_bundle_sha256": self.bundle_sha,
            "runtime_original_sha256": self.manifest["original_sha256"],
            "source_revision": self.manifest.get("source_revision"),
            "reasoning_effort": self.reasoning_effort,
        }
