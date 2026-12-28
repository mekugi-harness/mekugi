# syntax=docker/dockerfile:1

# Pre-baked Ubuntu 24.04 LTS CI base image for Mekugi (glibc 2.39 compatible).
# Includes Linux toolchains, linters, native build dependencies, and caches
# for Bun, Go, Ruff, Cargo (including rusty_v8 submodules), and prebuilt V8 artifacts.
ARG BASE_IMAGE=ubuntu:24.04@sha256:562111b88caa79c71391c0c4d3c2114a7d5c35915c20561fd893cb1e07929e6b
FROM ${BASE_IMAGE}

ARG TARGETARCH
ARG GO_VERSION=1.27.3
ARG NODE_VERSION=26.13.1
ARG BUN_VERSION=1.4.5
ARG JUST_VERSION=1.51.0
ARG GOLANGCI_LINT_VERSION=2.14.0
ARG DEADCODE_VERSION=0.51.0
ARG SCCACHE_VERSION=0.19.0
ARG NEXTEST_VERSION=0.9.152
ARG UV_VERSION=0.13.5

# 1. System build deps, ripgrep, mold, and GitHub CLI.
RUN set -eux; \
    export DEBIAN_FRONTEND=noninteractive; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      bash \
      build-essential \
      ca-certificates \
      clang \
      cmake \
      curl \
      git \
      gnupg \
      jq \
      libcap-dev \
      libclang-dev \
      libssl-dev \
      mold \
      pkg-config \
      procps \
      python3 \
      python3-venv \
      ripgrep \
      sudo \
      unzip \
      xz-utils \
      z3 \
      zstd; \
    install -m 0755 -d /etc/apt/keyrings; \
    curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
      -o /etc/apt/keyrings/githubcli-archive-keyring.gpg; \
    chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg; \
    printf 'deb [arch=%s signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main\n' \
      "$(dpkg --print-architecture)" > /etc/apt/sources.list.d/github-cli.list; \
    apt-get update; \
    apt-get install -y --no-install-recommends gh; \
    rm -rf /var/lib/apt/lists/*

# 2. Go toolchain (CGO-enabled, satisfies go.mod).
RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64|arm64) goarch="${TARGETARCH}" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://go.dev/dl/go${GO_VERSION}.linux-${goarch}.tar.gz" -o /tmp/go.tar.gz; \
    rm -rf /usr/local/go; \
    tar -C /usr/local -xzf /tmp/go.tar.gz; \
    rm -f /tmp/go.tar.gz; \
    /usr/local/go/bin/go version | grep -q "go${GO_VERSION}"

# 3. Node.js LTS.
RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64) nodearch="x64" ;; \
      arm64) nodearch="arm64" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    node_prefix="node-v${NODE_VERSION}-linux-${nodearch}"; \
    curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/${node_prefix}.tar.xz" -o /tmp/node.tar.xz; \
    tar -C /usr/local --strip-components=1 -xJf /tmp/node.tar.xz \
      "${node_prefix}/bin" \
      "${node_prefix}/include" \
      "${node_prefix}/lib" \
      "${node_prefix}/share"; \
    rm -f /tmp/node.tar.xz; \
    /usr/local/bin/node --version | grep -q "v${NODE_VERSION}"

# 4. Bun (for mekugi-webui).
RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64) bunarch="x64" ;; \
      arm64) bunarch="aarch64" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/bun-linux-${bunarch}.zip" -o /tmp/bun.zip; \
    unzip -q /tmp/bun.zip -d /tmp/bun; \
    install -m 0755 "/tmp/bun/bun-linux-${bunarch}/bun" /usr/local/bin/bun; \
    ln -sf /usr/local/bin/bun /usr/local/bin/bunx; \
    rm -rf /tmp/bun /tmp/bun.zip; \
    /usr/local/bin/bun --version | grep -q "${BUN_VERSION}"

# 5. Pinned CLI tools: just, golangci-lint, sccache, cargo-nextest, uv, deadcode.
RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64) \
        rust_triple="x86_64-unknown-linux-musl"; gnu_triple="x86_64-unknown-linux-gnu"; goarch="amd64"; \
        uv_sha256="f68d291c75783122dad58ab77def0e13f3233f358731db5d6d7e8715603b928f" ;; \
      arm64) \
        rust_triple="aarch64-unknown-linux-musl"; gnu_triple="aarch64-unknown-linux-gnu"; goarch="arm64"; \
        uv_sha256="4bb69cf95ed13f23713bb7bc09f241896ea0c75b7c557e615a20604b82f9c403" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/casey/just/releases/download/${JUST_VERSION}/just-${JUST_VERSION}-${rust_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin just; \
    /usr/local/bin/just --version | grep -q "${JUST_VERSION}"; \
    curl -fsSL "https://github.com/golangci/golangci-lint/releases/download/v${GOLANGCI_LINT_VERSION}/golangci-lint-${GOLANGCI_LINT_VERSION}-linux-${goarch}.tar.gz" \
      | tar -xz -C /usr/local/bin --strip-components=1 "golangci-lint-${GOLANGCI_LINT_VERSION}-linux-${goarch}/golangci-lint"; \
    /usr/local/bin/golangci-lint version | grep -q "${GOLANGCI_LINT_VERSION}"; \
    curl -fsSL "https://github.com/mozilla/sccache/releases/download/v${SCCACHE_VERSION}/sccache-v${SCCACHE_VERSION}-${rust_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin --strip-components=1 "sccache-v${SCCACHE_VERSION}-${rust_triple}/sccache"; \
    /usr/local/bin/sccache --version | grep -q "${SCCACHE_VERSION}"; \
    curl -fsSL "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/cargo-nextest-${NEXTEST_VERSION}-${gnu_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin cargo-nextest; \
    /usr/local/bin/cargo-nextest --version | grep -q "${NEXTEST_VERSION}"; \
    curl -fsSL "https://github.com/astral-sh/uv/releases/download/${UV_VERSION}/uv-${gnu_triple}.tar.gz" -o /tmp/uv.tar.gz; \
    echo "${uv_sha256}  /tmp/uv.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/uv.tar.gz -C /usr/local/bin --strip-components=1 "uv-${gnu_triple}/uv"; \
    rm -f /tmp/uv.tar.gz; \
    test "$(uv self version --short)" = "${UV_VERSION}"; \
    GOBIN=/usr/local/bin /usr/local/go/bin/go install "golang.org/x/tools/cmd/deadcode@v${DEADCODE_VERSION}"; \
    /usr/local/go/bin/go clean -cache -modcache; \
    command -v deadcode

ENV GOPATH=/opt/go \
    GOMODCACHE=/opt/go/pkg/mod \
    GOBIN=/usr/local/bin \
    CARGO_HOME=/opt/cargo \
    RUSTUP_HOME=/opt/rustup \
    RUSTUP_AUTO_INSTALL=0 \
    BUN_INSTALL_CACHE_DIR=/opt/bun/cache \
    UV_CACHE_DIR=/opt/uv/cache \
    CODEX_V8_CACHE_ROOT=/opt/v8-artifacts \
    CGO_ENABLED=1 \
    CARGO_NET_GIT_FETCH_WITH_CLI=true \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold" \
    RUST_MIN_STACK=8388608 \
    PATH="/opt/cargo/bin:/usr/local/go/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

# 6. Pinned Rust toolchain (read from codex-rs/rust-toolchain.toml; RUSTUP_AUTO_INSTALL=0 prevents re-install).
RUN --mount=type=bind,source=codex-rs/rust-toolchain.toml,target=/tmp/rust-toolchain.toml,readonly \
    set -eux; \
    rust_toolchain="$(python3 -c 'import tomllib; print(tomllib.load(open("/tmp/rust-toolchain.toml", "rb"))["toolchain"]["channel"])')"; \
    rust_components="$(python3 -c 'import tomllib; print(" ".join(tomllib.load(open("/tmp/rust-toolchain.toml", "rb"))["toolchain"].get("components", [])))')"; \
    mkdir -p /opt/cargo /opt/rustup /opt/go/pkg/mod /opt/bun/cache /opt/v8-artifacts; \
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --no-modify-path --profile minimal --default-toolchain "${rust_toolchain}"; \
    if [ -n "${rust_components}" ]; then \
      rustup component add ${rust_components}; \
    fi; \
    rustc --version | grep -q "${rust_toolchain}"; \
    cargo --version

# Browser tests run only on Linux amd64. Verify reuse offline outside root's HOME.
ENV PLAYWRIGHT_BROWSERS_PATH=/opt/ms-playwright
RUN --mount=type=bind,source=.github/ci-image/playwright.sh,target=/tmp/playwright.sh \
    --mount=type=bind,source=mekugi-webui/app/package.json,target=/tmp/webui-package.json \
    set -eux; \
    if [ "$TARGETARCH" = amd64 ]; then \
      CI=1 DEBIAN_FRONTEND=noninteractive bash /tmp/playwright.sh /tmp/webui-package.json; \
      chmod -R a+rX "$PLAYWRIGHT_BROWSERS_PATH"; \
      rm -rf /var/lib/apt/lists/*; \
    fi
RUN --network=none --mount=type=bind,source=.github/ci-image/playwright.sh,target=/tmp/playwright.sh \
    --mount=type=bind,source=mekugi-webui/app/package.json,target=/tmp/webui-package.json \
    if [ "$TARGETARCH" = amd64 ]; then \
      su -s /bin/sh nobody -c 'HOME=/tmp CI=1 bash /tmp/playwright.sh /tmp/webui-package.json'; \
    fi

# 7. Pre-warm Bun dependency cache.
RUN --mount=type=bind,source=mekugi-webui/app/package.json,target=/tmp/bun-warm/package.json \
    --mount=type=bind,source=mekugi-webui/app/bun.lock,target=/tmp/bun-warm/bun.lock \
    set -eux; \
    mkdir -p /tmp/bun-work; \
    cp /tmp/bun-warm/package.json /tmp/bun-warm/bun.lock /tmp/bun-work/; \
    cd /tmp/bun-work && bun install --frozen-lockfile --no-progress --no-summary; \
    rm -rf /tmp/bun-work

# 8. Pre-warm Go module cache for the workspace.
RUN --mount=type=bind,source=.,target=/tmp/repo,readonly \
    cd /tmp/repo && go mod download

# 9. Pre-warm Cargo registry, git repos (including rusty_v8 + Chromium submodules), and prebuilt V8 artifacts.
RUN --mount=type=bind,source=.,target=/tmp/repo,readonly \
    set -eux; \
    cd /tmp/repo/codex-rs; \
    cargo fetch --locked; \
    cargo metadata --locked --format-version 1 >/dev/null; \
    CODEX_REPO_ROOT=/tmp/repo python3 -c "import subprocess, sys; from pathlib import Path; sys.path.insert(0, '/tmp/repo/scripts'); from codex_package.targets import TARGET_SPECS; from codex_package.v8 import fetch_codex_v8_artifacts; v = subprocess.check_output(['rustc', '-vV'], text=True); t = next(l.removeprefix('host: ') for l in v.splitlines() if l.startswith('host: ')); fetch_codex_v8_artifacts(TARGET_SPECS[t], cache_root=Path('/opt/v8-artifacts'))"

# 10. Warm the hash-checked pip sync used by just fmt-check, then prove offline reuse.
RUN --mount=type=bind,source=.,target=/tmp/repo,readonly \
    cd /tmp/repo && python3 codex-rs/scripts/run_locked_python_tool.py --project scripts ruff --version
RUN --network=none --mount=type=bind,source=.,target=/tmp/checkout,readonly \
    cd /tmp/checkout && HOME=/tmp/ci-home UV_OFFLINE=1 python3 codex-rs/scripts/run_locked_python_tool.py --project scripts ruff --version

LABEL org.opencontainers.image.source="https://github.com/mekugi-harness/mekugi"
LABEL org.opencontainers.image.description="Pre-baked Ubuntu 24.04 CI base image for Mekugi"
LABEL org.opencontainers.image.licenses="MIT AND Apache-2.0"
