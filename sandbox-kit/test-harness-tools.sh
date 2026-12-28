#!/bin/sh
# Fixture tests for sandbox-kit/mekugi-sync-harness-tools.
set -eu

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd -P)"
UPDATER="$SCRIPT_DIR/mekugi-sync-harness-tools"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/test-harness-tools.XXXXXX")"
trap 'rm -rf -- "$TMP"' EXIT HUP INT TERM

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

make_fake_tool() {
    dest="$1"
    tool="$2"
    ver="$3"
    cat > "$dest" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ]; then
    printf '%s %s\n' "$tool" "$ver"
    exit 0
fi
exit 0
EOF
    chmod 0755 "$dest"
}

publish_release() {
    repo_root="$1"
    tool="$2"
    ver="$3"
    triple="$4"
    corrupt="${5:-0}"
    tag="v$ver"
    stem="${tool}-${tag}-${triple}"
    stage="$TMP/stage-${tool}-${ver}-${triple}"
    rm -rf -- "$stage"
    mkdir -p "$stage/$stem"
    make_fake_tool "$stage/$stem/$tool" "$tool" "$ver"

    dl_dir="$repo_root/$tool/releases/download/$tag"
    latest_dir="$repo_root/$tool/releases/latest/download"
    mkdir -p "$dl_dir" "$latest_dir"
    tar -czf "$dl_dir/${stem}.tar.gz" -C "$stage" "$stem"
    sum="$(sha256_file "$dl_dir/${stem}.tar.gz")"
    if [ "$corrupt" = "1" ]; then
        sum="0000000000000000000000000000000000000000000000000000000000000000"
    fi
    printf '%s  %s.tar.gz\n' "$sum" "$stem" > "$dl_dir/SHA256SUMS.txt"
    cp "$dl_dir/SHA256SUMS.txt" "$latest_dir/SHA256SUMS.txt"
}

REPO="$TMP/releases"
TRIPLE="x86_64-unknown-linux-gnu"
BASE_URL="file://$REPO"

# 1. --build installs pinned versions cleanly
publish_release "$REPO" kantei 0.10.1 "$TRIPLE"
publish_release "$REPO" kagami 0.14.2 "$TRIPLE"
publish_release "$REPO" togi 0.1.3 "$TRIPLE"

SYS_BIN="$TMP/sys-bin"
AGENT_BIN="$TMP/agent-bin"
CACHE="$TMP/cache"

MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$SYS_BIN" \
KANTEI_VERSION="0.10.1" KAGAMI_VERSION="0.14.2" TOGI_VERSION="0.1.3" \
    "$UPDATER" --build

test "$("$SYS_BIN/kantei" --version)" = "kantei 0.10.1"
test "$("$SYS_BIN/kagami" --version)" = "kagami 0.14.2"
test "$("$SYS_BIN/togi" --version)" = "togi 0.1.3"

# 2. Runtime prep skips when already current and writes 1h cache stamp
MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$AGENT_BIN" \
MEKUGI_HARNESS_FALLBACK_BIN_DIR="$SYS_BIN" \
MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
    "$UPDATER"

test ! -e "$AGENT_BIN/kantei"
test -f "$CACHE/last-check"

# 3. Newer release updates into AGENT_BIN when --force is passed (and cache skips without --force)
publish_release "$REPO" kantei 0.10.2 "$TRIPLE"
publish_release "$REPO" togi 0.2.0 "$TRIPLE"

MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$AGENT_BIN" \
MEKUGI_HARNESS_FALLBACK_BIN_DIR="$SYS_BIN" \
MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
    "$UPDATER"
test ! -e "$AGENT_BIN/kantei"

MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$AGENT_BIN" \
MEKUGI_HARNESS_FALLBACK_BIN_DIR="$SYS_BIN" \
MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
    "$UPDATER" --force

test "$("$AGENT_BIN/kantei" --version)" = "kantei 0.10.2"
test "$("$AGENT_BIN/togi" --version)" = "togi 0.2.0"
test ! -e "$AGENT_BIN/kagami"

# 4. Corrupt checksum rejects update and retains working binary (non-fatal at runtime)
publish_release "$REPO" kantei 0.10.3 "$TRIPLE" 1
MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$AGENT_BIN" \
MEKUGI_HARNESS_FALLBACK_BIN_DIR="$SYS_BIN" \
MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
    "$UPDATER" --force

test "$("$AGENT_BIN/kantei" --version)" = "kantei 0.10.2"

# 5. Corrupt checksum is fatal in --build mode
if MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
   MEKUGI_HARNESS_ARCH="x86_64" \
   MEKUGI_HARNESS_BIN_DIR="$TMP/bad-build" \
   KANTEI_VERSION="0.10.3" KAGAMI_VERSION="0.14.2" TOGI_VERSION="0.1.3" \
       "$UPDATER" --build 2>/dev/null; then
    printf 'FAIL: expected --build to fail on corrupt checksum\n' >&2
    exit 1
fi

# 6. Unavailable source is non-fatal when baseline works, fatal when no baseline exists
MEKUGI_HARNESS_BASE_URL="file://$TMP/does-not-exist" \
MEKUGI_HARNESS_ARCH="x86_64" \
MEKUGI_HARNESS_BIN_DIR="$AGENT_BIN" \
MEKUGI_HARNESS_FALLBACK_BIN_DIR="$SYS_BIN" \
MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
    "$UPDATER" --force

if MEKUGI_HARNESS_BASE_URL="file://$TMP/does-not-exist" \
   MEKUGI_HARNESS_ARCH="x86_64" \
   MEKUGI_HARNESS_BIN_DIR="$TMP/empty-bin" \
   MEKUGI_HARNESS_FALLBACK_BIN_DIR="$TMP/empty-sys" \
   MEKUGI_HARNESS_CACHE_DIR="$CACHE" \
       "$UPDATER" --force 2>/dev/null; then
    printf 'FAIL: expected runtime prep to fail when no baseline exists\n' >&2
    exit 1
fi

# 7. Wrong architecture (manifest lacks aarch64) fails in --build
if MEKUGI_HARNESS_BASE_URL="$BASE_URL" \
   MEKUGI_HARNESS_ARCH="aarch64" \
   MEKUGI_HARNESS_BIN_DIR="$TMP/arm-build" \
   KANTEI_VERSION="0.10.1" KAGAMI_VERSION="0.14.2" TOGI_VERSION="0.1.3" \
       "$UPDATER" --build 2>/dev/null; then
    printf 'FAIL: expected --build to fail on missing arch\n' >&2
    exit 1
fi

printf 'All mekugi-sync-harness-tools tests passed.\n'
