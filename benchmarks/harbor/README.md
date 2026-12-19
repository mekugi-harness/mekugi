# Mekugi × Harbor (Terminal-Bench 4.1)

This integration runs the pinned native Mekugi runtime through Harbor's unmodified
task environments and verifiers. It uses the official CPU-only 4.1 release
(63 tasks) by default. The full 66-task release requires appropriate GPU support.
The tested Harbor release is 0.28.0.

## Billing and credentials

This adapter uses the existing native Mekugi/Codex ChatGPT login path, not a
custom API gateway. Supply an explicitly authorized local native `auth.json`
file (private permissions, no API key). The launcher clears API key/endpoint
environment overrides, forces ChatGPT login in Mekugi, and never falls back to
an API key. Model entitlement, credits, and limits remain controlled by the
provider. The wrapper does not retry quota failures; it stops new Mekugi
inference for that job when a recognized usage-limit error occurs. Harbor
may still record subsequent slots as errors. Stop the job if the provider
rejects the login or reaches its limit. Do not circumvent account limits.

Use subscription runs only for workloads permitted by your plan and the
provider. See [Codex usage limits](https://help.openai.com/en/articles/20001625-understanding-chatgpt-and-codex-usage-limits)
and [ChatGPT plan usage for open-source clients](https://developers.openai.com/siwc/token-sharing-open-source).
Harbor documents native Codex login for personal task development; it is not a
guarantee that a subscription permits bulk evaluation. Check eligibility before
running a whole suite. If your native login is not entitled, use a supported
authorization route or API billing; do not try to bypass the restriction.

**Security:** A native login is copied into each local task container, outside
the log directory, with mode 0600; it is removed with the isolated home at
cleanup. It is still accessible to the agent/task user inside that container.
Use trusted tasks/images, an explicitly authorized dedicated login, a local
Docker daemon, and no unrelated host mounts. Do not run these credentials on
third-party cloud environments, expose them in logs, or upload raw jobs without
review. Native token refresh in an ephemeral task may require you to sign in
again on the host. The adapter does not copy refreshed credentials back from
task containers. Login files must never be committed.

## Install

On the Linux machine that will run Docker (same CPU architecture as the tasks):

```bash
cd ~/projects/mekugi/benchmarks/harbor
uv venv --python 3.12 ~/.cache/mekugi-harbor/venv
uv pip install --python ~/.cache/mekugi-harbor/venv/bin/python -e '.[bundle]'
```

Freeze a trusted installed runtime, not a moving release URL. The bundle tool
copies the three native executables and model catalog with their hashes, then
packages private ELF loaders and libraries so older task distributions need not
upgrade system glibc. It never copies your config, home, or credentials.
If you know the verified source revision of those exact binaries, provide
`--source-revision <commit>`; otherwise the manifest intentionally leaves it
unknown. Use the same immutable bundle for every trial.

```bash
MHB="$HOME/.cache/mekugi-harbor/venv/bin/mekugi-harbor"
BUNDLE="$HOME/.cache/mekugi-harbor/runtime.tar.gz"
LOGIN="$HOME/.codex/auth.json"  # Prefer a dedicated authorized native login.

just harbor-bundle
```

Run `just harbor-bundle` after each `just install` whose runtime you want to
benchmark. The recipe uses the same Go installation directory as
`just install` (`GOBIN`, or the first `GOPATH` entry's `bin`).
It does not build, install or start inference. Do not refresh the bundle
during an active benchmark job.

For an installed release outside the Go installation directory, pass
`just harbor-bundle --runtime-dir "$HOME/.local/bin"`. The recipe forwards
additional bundler options, including `--output` and `--source-revision`.
The binaries and model catalog must all be from the same runtime.

## Run

First do a dry run. The "no API key selected" notice is expected: Harbor's
generic key report does not verify native ChatGPT login or model entitlement.

```bash
"$MHB" run --bundle "$BUNDLE" --login-file "$LOGIN" \
  --task telecom-entity-resolution --job-name mekugi-sol-check --dry-run
```

Remove `--dry-run` and choose a new job name for one real task attempt.
Defaults: GPT-6.2 Sol, max reasoning, one concurrent trial, one attempt, no
automatic retries or uploads, disabled native web search. The wrapper adds
only the native inference/auth hosts to Harbor's existing task network policy.

For a full personal CPU sweep **only if your provider/plan permits it**:

```bash
"$MHB" run --bundle "$BUNDLE" --login-file "$LOGIN" \
  --all --job-name mekugi-sol-tb41-cpu
```

Use `--attempts 5` for repeated trials if authorized. This is 315 attempts on the
CPU dataset, not the full leaderboard's 330. For local GPU-equipped machines,
`--dataset full` selects the original 66-task release; GPU execution has not
been validated by this integration.

## Stock baseline and results

Run the same task set, model, effort, attempt count, and network policy with
the stock Codex adapter. Pin the version matching the Mekugi fork's base
(0.173.0 for the Dec 11 runtime; specify a different version for a different
runtime). Harbor's built-in Codex adapter supports the explicit local
`CODEX_AUTH_JSON_PATH` route; the wrapper selects it and clears API keys.

```bash
"$MHB" run --agent codex --stock-version 0.173.0 --login-file "$LOGIN" \
  --task telecom-entity-resolution --job-name codex-sol-check
```

Change the same selection to `--all` for both arms if authorized. Do not compare
a 63-task CPU result directly with the full 66-task leaderboard. Match task
revisions, timeouts, resources, effort, and repetitions. The published full
leaderboard is at <https://www.tbench.ai/>; Harbor Hub also lists the
[CPU-only dataset](https://hub.harborframework.com/orgs/terminal-bench/datasets/terminal-bench-cpu-only).

Inspect completed results:

```bash
"$HOME/.cache/mekugi-harbor/venv/bin/harbor" view \
  "$HOME/.local/state/mekugi-harbor/jobs"
```

Each job has `result.json`, individual trial results, native session rollouts
and ATIF trajectories. The adapter reuses Harbor's Codex trajectory conversion
for root/child usage; it labels Mekugi and its immutable bundle hash separately.
Harbor reports cached input as a subset of input, and reasoning as part of
output. Its USD estimates use LiteLLM's pricing table, including request-level
cache rates when available. They are **API-equivalent estimates**, not the
subscription invoice. Missing cost coverage must not be interpreted as zero.
Compare accuracy including errors, total token use, per-task duration, and
estimated USD per verified success. For full scientific comparisons report
planned/completed/error counts and the bundle manifest. Do not upload
credentials or unreviewed private transcripts.

## Offline validation

Run `just harbor-test` from the repository root on glibc-based Linux with
Go, just, uv and ldd on your path. The bundle test uses a dynamically
linked `/usr/bin/printf`. CI runs the same check. The first run may
download Python 3.12 and dependencies.

The tests check the adapter's headless command and bundle with a temporary
Go client, a fake app-server and local ELF fixtures. They need no login,
installed Mekugi runtime or Docker daemon.
Expect pytest to skip the Docker test even if its opt-in variable is set.

To include the separate Docker lifecycle check, use the environment from
[Install](#install) and run this from `benchmarks/harbor` with local Docker.

```bash
LITELLM_LOCAL_MODEL_COST_MAP=True MEKUGI_HARBOR_DOCKER_TEST=1 \
  "$HOME/.cache/mekugi-harbor/venv/bin/python" -m unittest discover -s tests -v
```

The Docker lifecycle test uses synthetic credentials and a synthetic runtime,
checks the verifier reward, usage, no API fallback, and credential cleanup.
The native smoke test uses real binaries but a localhost-only mock Responses
provider, in a disposable container with networking disabled. For example:

```bash
docker run --rm --network none --user 0 --entrypoint sh \
  -v "$BUNDLE:/tmp/runtime.tar.gz:ro" \
  -v "$PWD/tests/native_smoke.py:/tmp/native_smoke.py:ro" \
  codex-ab:0.1.0 -ec 'mkdir -p /installed-agent/mekugi-runtime;
    tar -xzf /tmp/runtime.tar.gz -C /installed-agent/mekugi-runtime;
    python3 /tmp/native_smoke.py'
```

The example image is the existing local codex-setup-ab development image;
any compatible Linux image with Python 3 and the task shell utilities works.
These offline checks do not prove that the real provider will admit the user's
selected model or plan. The first real task verifies that admission.
