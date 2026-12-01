#!/usr/bin/env bash
set -euo pipefail

export CARGO_INCREMENTAL=0
# Use system Git for V8's nested Git dependencies instead of libgit2.
export CARGO_NET_GIT_FETCH_WITH_CLI=true
export RUSTC_WRAPPER=sccache
export SCCACHE_DIR="${SCCACHE_DIR:-${RUNNER_TEMP:-/tmp}/sccache}"
export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-8G}"
export SCCACHE_IDLE_TIMEOUT="${SCCACHE_IDLE_TIMEOUT:-0}"
if [[ "$RUNNER_OS" == Linux ]]; then
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS='-C link-arg=-fuse-ld=mold'
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS='-C link-arg=-fuse-ld=mold'
  # Allow rustup to install a newer toolchain if the checkout bumps the pin.
  export RUSTUP_AUTO_INSTALL=1
fi

status=0
python3 runtime/build.py "$@" || status=$?
if [[ "${GITHUB_ACTIONS:-}" == true ]] && command -v sccache >/dev/null 2>&1; then
  echo "::group::sccache stats"
  sccache --show-stats || true
  echo "::endgroup::"
fi
exit "$status"
