# Mekugi Dev Sandbox Kit

A [Docker Sandboxes v3](https://docs.docker.com/ai/sandboxes/customize/)
workload kit (`schemaVersion: "3"`, `kind: workload`) providing a pinned Ubuntu
26.04 LTS Linux environment for building, testing, linting, and formatting
**Mekugi** (`mekugi-tui`, `mekugi-webui`, and the native Rust runtime in
`codex-rs`).

Published multi-architecture (`linux/amd64`, `linux/arm64`) to Docker Hub at
`docker.io/yusing/mekugi-dev` by
[`.github/workflows/sandbox-kit.yml`](../.github/workflows/sandbox-kit.yml).

## What is included

Built on digest-pinned `ubuntu:26.04` (non-root `agent` UID/GID 1000
with passwordless `sudo`, Docker Engine) with toolchains matching
[`.github/workflows/release.yml`](../.github/workflows/release.yml),
[`Dockerfile`](../Dockerfile), and repository manifests:

- **Go 1.27.3** (CGO enabled), `golangci-lint` 2.14.0, `deadcode` 0.51.0
- **Rust 1.101.0** via `rustup` (`clippy`, `rustfmt`, `rust-src` matching [`codex-rs/rust-toolchain.toml`](../codex-rs/rust-toolchain.toml)), `mold` linker, `cargo-nextest` 0.9.152
- **Node.js 26.13.1** (LTS) and **Bun 1.4.5**
- **Just 1.51.0**, **Python 3**, **`uv` 0.13.10** (for `just fmt` locked `ruff`), `kantei` 0.10.1, `kagami` 0.14.2, `togi` 0.1.3 (plus `mekugi-sync-harness-tools` for runtime prep updates), `ripgrep`, `clang`/`gcc`/`cmake`, `pkg-config`, `libcap-dev`, `libssl-dev`, `zlib1g-dev`
- **Capabilities**: default compute (`4` vCPU, `8g` RAM via `resources@1`),
  optional Docker-in-Docker (`dockerd@1`, `privileged@1`), optional persistent
  cache volumes (`volume@1` for Go builds, Cargo registry/git, Rust artifacts,
  Bun, and `uv`), and a scoped `network-policy@1` egress allowlist (Go,
  Cargo/rustup, GitHub/prebuilt V8, npm/Bun, PyPI, Ubuntu/Docker apt,
  Docker Hub, and GHCR)

Cargo uses [cargo-cas-restore](https://github.com/yusing/cargo-cas-restore)
by default. The dev profile disables incremental compilation. Set
`CARGO_INCREMENTAL=1` to opt back in without losing cache reuse.

Runtimes that provision the optional volume at
`/home/agent/.cache/rust/cas` persist artifacts there. Docker Cloud
does not provision it automatically. Use the sandbox disk instead of
mounting a small cloud volume, and reuse the sandbox to keep artifacts.

With sandbox lifecycle hooks enabled, the agent runs garbage collection
in the background at startup and hourly thereafter. The retention target
is 4 GiB (`CARGO_CAS_MAX_SIZE=4G`), not a hard quota. Plain `docker run`
does not run kit hooks.
Run `cargo-cas-restore stats --detail` to inspect reuse or
`cargo-cas-restore gc` to trim the cache. Set `CARGO_CAS_DISABLE=1` for
a build without restoration or publication.

Run `mekugi-sync-harness-tools` during sandbox prep to refresh `kantei`,
`kagami`, and `togi` into `/home/agent/.local/bin` from GitHub release
`SHA256SUMS.txt` manifests (1-hour cache, SHA256-verified, non-fatal fallback
to the baked baseline on network failure).

The kit includes WebP tools, Z3, protoc, `cargo-cas-launch` (wired through
`/home/agent/.local/bin/cargo`), Xvfb, and DejaVu, Liberation, CJK and emoji
fonts. Story and gallery hooks use
Chromium installed for the WebUI’s pinned Playwright version. Leave
`/home/agent/.cache/ms-playwright` unmounted so the image copy is visible.
For a checkout with a different pin, run `bunx playwright install chromium`
in `mekugi-webui/app` after installing project dependencies.

Browser-based WebUI tests (`MEKUGI_TEST_WEBUI_BROWSER=1`) require Chrome and
`agent-browser`, which are not bundled in this image.

## Run

Requires the [`sbx` CLI](https://docs.docker.com/ai/sandboxes/install/).

Run the published Docker Hub kit against the current repository checkout (`.`):

```sh
sbx run docker.io/yusing/mekugi-dev:latest .
```

Or run on Docker Agentic Platform cloud sandboxes:

```sh
sbx --cloud run docker.io/yusing/mekugi-dev:latest
```

Compose with a v3 agent mixin (which brings the coding agent binary, credentials,
and provider egress):

```sh
sbx run docker.io/yusing/mekugi-dev:latest --kit sbx/codex-mixin:latest .
```

Increase compute when compiling the native Rust runtime:

```sh
sbx run docker.io/yusing/mekugi-dev:latest --cpus 8 --memory 16g .
```

Or override the kit's `memory` argument directly with `--kit-arg memory=16g`.

The image uses the repository’s Go and Playwright pins. To test or
build the kit locally, stage the manifests in its build context first,
as CI does. Run from the repository root:

```sh
cp go.mod go.sum mekugi-webui/app/package.json sandbox-kit/
sbx run ./sandbox-kit .
```

## Build and publish

[`.github/workflows/sandbox-kit.yml`](../.github/workflows/sandbox-kit.yml)
validates `linux/amd64` and `linux/arm64` builds on pull requests and publishes
`docker.io/yusing/mekugi-dev` (`latest`, the `version` in
`mekugi-dev.yaml`, and `sha-<commit>`) on pushes to `main` and manual workflow
dispatches.

To build and push manually, use a `docker-container` Buildx builder so
multi-platform exports preserve the `vnd.docker.sandbox.kit.descriptor` manifest
annotation (the classic `docker` driver can drop manifest annotations):

```sh
docker buildx create --name kit-builder --driver docker-container --bootstrap
docker login
cp go.mod go.sum mekugi-webui/app/package.json sandbox-kit/
docker buildx build --builder kit-builder ./sandbox-kit \
  --file ./sandbox-kit/mekugi-dev.yaml \
  --platform linux/amd64,linux/arm64 \
  --provenance=mode=min \
  --tag docker.io/yusing/mekugi-dev:1.6.1 \
  --tag docker.io/yusing/mekugi-dev:latest \
  --push
```

Validate a published OCI artifact with
`kit-tck validate docker.io/yusing/mekugi-dev:latest`.

Override any pinned toolchain version at build time with `--build-arg`, using
the kit argument name declared in `mekugi-dev.yaml`:

```sh
cp go.mod go.sum mekugi-webui/app/package.json sandbox-kit/
docker buildx build --builder kit-builder ./sandbox-kit \
  --file ./sandbox-kit/mekugi-dev.yaml \
  --platform linux/amd64,linux/arm64 \
  --provenance=mode=min \
  --build-arg goVersion=1.27.3 \
  --build-arg rustToolchain=1.101.0 \
  --tag docker.io/yusing/mekugi-dev:1.6.1 \
  --push
```

See [`docs/contributing/development.md`](../docs/contributing/development.md)
for Mekugi build, test, and lint workflows.
