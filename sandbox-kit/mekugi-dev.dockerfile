# syntax=docker/dockerfile:1

# Ubuntu 26.04 LTS development environment workload for Mekugi (Go + Rust/V8 +
# Bun/Node + Just + uv + linters + Docker Engine), built for Docker Sandboxes
# v3 kits.
#
# Built directly from digest-pinned Ubuntu 26.04 LTS supplying the sbx@1
# platform floor (bash, non-root `agent` UID/GID 1000 with passwordless sudo,
# git, CA store, /etc/sandbox-persistent.sh) and Docker Engine from Docker's
# Ubuntu repository.
ARG BASE_IMAGE=ubuntu:26.04@sha256:d66b366dac61b575bee2aef07e9c26e8070096fbe84a3d4d3eb0da069b5d76db
FROM ${BASE_IMAGE}

ARG BASE_IMAGE
ARG TARGETARCH
ARG GO_VERSION=1.27.3
ARG RUST_TOOLCHAIN=1.101.0
ARG NODE_VERSION=26.13.1
ARG BUN_VERSION=1.4.5
ARG JUST_VERSION=1.51.0
ARG GOLANGCI_LINT_VERSION=2.14.0
ARG DEADCODE_VERSION=0.51.0
ARG NEXTEST_VERSION=0.9.152
ARG UV_VERSION=0.13.10
ARG KANTEI_VERSION=0.10.1
ARG KAGAMI_VERSION=0.14.2
ARG TOGI_VERSION=0.1.3

# 1. Platform floor, Docker Engine, and Mekugi native/Go build dependencies.
#    Matches .github/workflows/release.yml and docs/contributing/development.md:
#    - build-essential, clang, libclang-dev, cmake: CGO (tree-sitter), BoringSSL, bindgen
#    - pkg-config, libcap-dev, libssl-dev, zlib1g-dev, mold: codex-rs / codex-bwrap / static OpenSSL / zlib / fast linking
#    - python3, python3-venv: runtime/build.py and scripts/format.py
#    - ripgrep: interpreter/query test fixtures and code search
#    - docker-ce + plugins: optional DinD via dockerd@1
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
      fontconfig \
      fonts-dejavu-core fonts-noto-cjk fonts-noto-color-emoji \
      fonts-freefont-ttf fonts-ipafont-gothic fonts-liberation \
      fonts-tlwg-loma-otf fonts-unifont fonts-wqy-zenhei \
      git \
      iproute2 \
      iptables \
      jq \
      libcap-dev \
      libclang-dev \
      libssl-dev \
      mold \
      pkg-config \
      procps \
      protobuf-compiler \
      python3 \
      python3-venv \
      ripgrep \
      sudo \
      unzip \
      webp \
      z3 \
      xz-utils \
      # Playwright Chromium on Ubuntu 26.04 (both architectures).
      libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 libatspi2.0-0t64 \
      libcairo2 libcups2t64 libdbus-1-3 libdrm2 libfontconfig1 libfreetype6 \
      libgbm1 libglib2.0-0t64 libnspr4 libnss3 libpango-1.0-0 \
      libx11-6 libx11-xcb1 libxcb1 libxcomposite1 libxdamage1 libxext6 \
      libxfixes3 libxkbcommon0 libxrandr2 xfonts-cyrillic xfonts-scalable xvfb \
      zlib1g-dev; \
    install -m 0755 -d /etc/apt/keyrings; \
    curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc; \
    chmod 0644 /etc/apt/keyrings/docker.asc; \
    codename="$(. /etc/os-release && printf '%s' "${VERSION_CODENAME}")"; \
    printf 'deb [arch=%s signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu %s stable\n' \
      "$(dpkg --print-architecture)" "${codename}" > /etc/apt/sources.list.d/docker.list; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      containerd.io \
      docker-buildx-plugin \
      docker-ce \
      docker-ce-cli \
      docker-compose-plugin; \
    rm -rf /var/lib/apt/lists/*

# 2. Go toolchain (CGO-enabled, matches Dockerfile and satisfies go.mod).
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

# 3. Node.js LTS for interpreter and query fixtures.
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

# 4. Bun (matches release.yml; required for mekugi-webui).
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

# 5. Just, golangci-lint, cargo-nextest, and uv (pinned multi-arch binaries).
RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64) rust_triple="x86_64-unknown-linux-musl"; gnu_triple="x86_64-unknown-linux-gnu"; goarch="amd64" ;; \
      arm64) rust_triple="aarch64-unknown-linux-musl"; gnu_triple="aarch64-unknown-linux-gnu"; goarch="arm64" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/casey/just/releases/download/${JUST_VERSION}/just-${JUST_VERSION}-${rust_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin just; \
    /usr/local/bin/just --version | grep -q "${JUST_VERSION}"; \
    curl -fsSL "https://github.com/golangci/golangci-lint/releases/download/v${GOLANGCI_LINT_VERSION}/golangci-lint-${GOLANGCI_LINT_VERSION}-linux-${goarch}.tar.gz" \
      | tar -xz -C /usr/local/bin --strip-components=1 "golangci-lint-${GOLANGCI_LINT_VERSION}-linux-${goarch}/golangci-lint"; \
    /usr/local/bin/golangci-lint version | grep -q "${GOLANGCI_LINT_VERSION}"; \
    curl -fsSL "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/cargo-nextest-${NEXTEST_VERSION}-${gnu_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin cargo-nextest; \
    /usr/local/bin/cargo-nextest --version | grep -q "${NEXTEST_VERSION}"; \
    curl -fsSL "https://github.com/astral-sh/uv/releases/download/${UV_VERSION}/uv-${rust_triple}.tar.gz" \
      | tar -xz -C /usr/local/bin --strip-components=1 "uv-${rust_triple}/uv" "uv-${rust_triple}/uvx"; \
    /usr/local/bin/uv --version | grep -q "${UV_VERSION}"

# 5b. Mekugi harness CLI tools (kantei, kagami, togi) and runtime prep updater.
COPY --chmod=0755 mekugi-sync-harness-tools /usr/local/bin/mekugi-sync-harness-tools
RUN KANTEI_VERSION="${KANTEI_VERSION}" \
    KAGAMI_VERSION="${KAGAMI_VERSION}" \
    TOGI_VERSION="${TOGI_VERSION}" \
    MEKUGI_HARNESS_ARCH="${TARGETARCH}" \
    /usr/local/bin/mekugi-sync-harness-tools --build

# 6. Rename Ubuntu's uid/gid 1000 account to `agent` (matching sbx@1 and agent mixins)
#    and prepare cache directories, proxy CA dir, and idempotent persistent shell env.
RUN <<'SCRIPT'
set -eux
usermod --login agent --home /home/agent --move-home ubuntu
groupmod --new-name agent ubuntu
usermod --shell /bin/bash --append --groups docker,sudo agent
printf 'agent ALL=(ALL) NOPASSWD:ALL\n' > /etc/sudoers.d/agent
chmod 0440 /etc/sudoers.d/agent
mkdir -p \
  /home/agent/workspace \
  /home/agent/.local/bin \
  /home/agent/.local/state \
  /home/agent/.config \
  /home/agent/.cache/uv \
  /home/agent/.bun/install/cache \
  /home/agent/go/bin \
  /home/agent/go/pkg/mod \
  /home/agent/.cargo/registry \
  /home/agent/.cargo/git \
  /home/agent/.rustup \
  /usr/local/share/ca-certificates
chown -R agent:agent /home/agent
cat > /etc/sandbox-persistent.sh <<'EOF'
export GOPATH=/home/agent/go
export GOBIN=/home/agent/go/bin
export CARGO_HOME=/home/agent/.cargo
export RUSTUP_HOME=/home/agent/.rustup
for _mekugi_dir in /usr/local/go/bin /home/agent/.cargo/bin /home/agent/go/bin /home/agent/.local/bin; do
  case ":$PATH:" in
    *":${_mekugi_dir}:"*) ;;
    *) PATH="${_mekugi_dir}:$PATH" ;;
  esac
done
unset _mekugi_dir
export PATH
EOF
chmod 0644 /etc/sandbox-persistent.sh
printf '. /etc/sandbox-persistent.sh\n' > /etc/profile.d/sandbox-persistent.sh
SCRIPT

# 7. Agent-owned toolchains: Go deadcode + pinned Rustup toolchain (matches codex-rs/rust-toolchain.toml).
USER agent
ENV HOME=/home/agent \
    GOPATH=/home/agent/go \
    GOBIN=/home/agent/go/bin \
    CARGO_HOME=/home/agent/.cargo \
    RUSTUP_HOME=/home/agent/.rustup \
    CGO_ENABLED=1 \
    CARGO_NET_GIT_FETCH_WITH_CLI=true \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold" \
    RUST_MIN_STACK=8388608 \
    NO_PROXY="localhost,127.0.0.1,::1,172.17.0.0/16" \
    no_proxy="localhost,127.0.0.1,::1,172.17.0.0/16" \
    BASH_ENV=/etc/sandbox-persistent.sh \
    PATH="/home/agent/.local/bin:/home/agent/go/bin:/home/agent/.cargo/bin:/usr/local/go/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

RUN go install "golang.org/x/tools/cmd/deadcode@v${DEADCODE_VERSION}" \
 && command -v deadcode \
 && go clean -cache -modcache

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --no-modify-path --profile minimal --default-toolchain "${RUST_TOOLCHAIN}" \
 && rustup component add clippy rustfmt rust-src \
 && rustc --version | grep -q "${RUST_TOOLCHAIN}" \
 && cargo --version

# 8. Pin cargo-cas-restore with the nextest managed-target launcher fix.
RUN cargo install --locked --git https://github.com/yusing/cargo-cas-restore \
      --rev 3913c290f501b5fe1cfcb18cf55320571539418c cargo-cas-restore \
 && test "$(cargo-cas-restore --version)" = 0.5.4 \
 && ln -s cargo-cas-restore "$CARGO_HOME/bin/cargo-cas-launch" \
 && printf '#!/bin/sh\nexec "%s/bin/cargo-cas-launch" "$@"\n' "$CARGO_HOME" > /home/agent/.local/bin/cargo \
 && chmod 0755 /home/agent/.local/bin/cargo \
 && mkdir -p /home/agent/.cache/rust/cas

ENV RUSTC_WRAPPER=/home/agent/.cargo/bin/cargo-cas-restore \
    CARGO_CAS_ALLOW_INCREMENTAL=1 \
    CARGO_CAS_MAX_SIZE=4G \
    CARGO_CAS_DIR=/home/agent/.cache/rust/cas

# Match the dev profile default without overriding custom profiles.
RUN printf '[profile.dev]\nincremental = false\n' > "$CARGO_HOME/config.toml"

# Verify the default and opt-in reuse without shipping artifacts or a warm CAS.
RUN --mount=type=tmpfs,target=/tmp <<'SCRIPT'
set -eu
cd /tmp
cwebp -version
protoc --version
z3 --version
fc-list :lang=zh family | grep -q 'Noto Sans CJK'
export CARGO_CAS_DIR=/tmp/cas CARGO_CAS_LOG=/tmp/cas.jsonl
cargo new --lib --vcs none cache_probe
cd cache_probe
cargo build --offline
target_dir=$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)
test -d "$target_dir"
test ! -e target
test -z "$(ls -A "$target_dir/debug/incremental")"
cargo nextest list --offline >/dev/null
test ! -e target
export CARGO_INCREMENTAL=1
cargo build --offline --target-dir first
test -n "$(ls -A first/debug/incremental)"
: > "$CARGO_CAS_LOG"
cargo build --offline --target-dir second
grep -q '"event":"hit"' "$CARGO_CAS_LOG"
: > "$CARGO_CAS_LOG"
cargo build --offline --target-dir second
test ! -s "$CARGO_CAS_LOG"
rm -rf "$HOME/.cache/rust/targets"
SCRIPT

# Visual hooks use the full Chromium channel from the WebUI's Playwright pin.
RUN --mount=type=bind,source=package.json,target=/tmp/webui-package.json \
    --mount=type=tmpfs,target=/tmp/npm \
    set -eu; \
    version=$(node -p "require('/tmp/webui-package.json').devDependencies.playwright"); \
    npm --cache /tmp/npm install --prefix "$HOME/.local/share/mekugi-browser" \
      --no-audit --no-fund "playwright@$version"; \
    cd "$HOME/.local/share/mekugi-browser"; \
    node_modules/.bin/playwright install chromium --no-shell; \
    "$(node -p "require('playwright').chromium.executablePath()")" --version

# Bake the locked modules into the agent's default cache. Keep manifest
# changes below the toolchain layers and the seed outside runtime mounts.
COPY --chown=agent:agent go.mod go.sum /home/agent/.local/share/mekugi-go/
RUN cd /home/agent/.local/share/mekugi-go && go mod download && go mod verify

# Transition: runtimes predating dockerd@1 start the engine for this label.
LABEL org.opencontainers.image.source="https://github.com/mekugi-harness/mekugi"
LABEL org.opencontainers.image.licenses="MIT AND Apache-2.0"
LABEL com.docker.sandboxes.start-docker="true"
LABEL com.docker.sandboxes.flavor="mekugi-dev"
LABEL com.docker.sandboxes.base="${BASE_IMAGE}"

WORKDIR /home/agent/workspace
ENTRYPOINT ["bash"]
CMD ["-l"]
