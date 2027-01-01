set quiet
set positional-arguments
export CODEX_REPO_ROOT := justfile_directory()

just := quote(just_executable())
workspace := 'go run -trimpath ./mekugi-tui/apps/mekugi/cmd/workspace'
go_commands := './mekugi-tui/apps/mekugi/cmd/mekugi'
launch := './mekugi-tui/apps/mekugi/internal/launch'
native_files := 'mekugi-app-server codex-code-mode-host'
native_data := 'mekugi-models.json gemini-web.ts'
install_bin := 'dir="${HOME:?HOME must be set}/.local/bin"'
install_ext_dir := 'ext_dir="${XDG_DATA_HOME:-${HOME:?HOME must be set}/.local/share}/mekugi/extensions/mekugi-gemini-sync"'
rtk := env('RTK', shell('command -v rtk >/dev/null && printf rtk || :'))
compact := if env('RTK', '1') == '' { '' } else { '1' }
tool_output := if rtk == '' { '' } else { rtk + ' err' }
test_mode := if compact == '' { 'run' } else { 'test' }
go_test := workspace + ' ' + test_mode + ' go test -trimpath'
cargo_quiet := if compact == '' { '' } else { '-q' }

[private]
default:
    {{ just }} --list

# Check imports and build the Go workspace, without building browser assets.
build: workspace-check
    go build -trimpath -ldflags='-s -w' ./...

# Build the Mekugi Gemini Sync Chrome extension into extensions/mekugi-gemini-sync/dist.
gemini-sync-extension:
    bun run extensions/mekugi-gemini-sync/scripts/build.mjs

# Stage the client, embedded browser UI, Gemini Sync extension and native runtime in bin/.
build-binaries: webui gemini-sync-extension build
    go build -trimpath -ldflags='-s -w' -o bin/ {{ go_commands }}
    python3 runtime/build.py build --output bin

[private]
_build-install: workspace-check webui gemini-sync-extension build-native
    go build -trimpath -ldflags='-s -w' -o bin/ {{ go_commands }}

[private]
_build-sandbox: _build-install
    tar -czf bin/webui.tar.gz -C mekugi-webui/dist app

[private]
[script('bash')]
_restore-webui:
    set -eu
    cd mekugi-webui/dist
    stage=$(mktemp -d .webui.XXXXXX)
    trap 'rm -rf "$stage"' EXIT
    tar -xzf ../../bin/webui.tar.gz -C "$stage"
    test -s "$stage/app/index.html"
    if [ -e app ]; then mv app "$stage/old"; fi
    mv "$stage/app" app

[private]
_install-sandbox: _restore-webui _install-built

[private]
[script('bash')]
_install-files:
    set -eu
    {{ install_bin }}
    mkdir -p "$dir"
    stage=$(mktemp -d "$dir/.mekugi-install.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    install -m 755 bin/mekugi "$stage/"
    for file in {{ native_files }}; do
        install -m 755 "bin/native/$file" "$stage/$file"
    done
    for file in {{ native_data }}; do
        install -m 644 "bin/native/$file" "$stage/"
    done
    for file in mekugi {{ native_files }} {{ native_data }}; do
        mv -f "$stage/$file" "$dir/$file"
    done
    if [ -d extensions/mekugi-gemini-sync/dist ]; then
        {{ install_ext_dir }}
        ext_parent=$(dirname "$ext_dir")
        mkdir -p "$ext_parent"
        ext_stage=$(mktemp -d "$ext_parent/.mekugi-gemini-sync.XXXXXX")
        trap 'rm -rf "$stage" "$ext_stage"' EXIT
        cp -R extensions/mekugi-gemini-sync/dist/. "$ext_stage/new"
        if [ -e "$ext_dir" ]; then mv "$ext_dir" "$ext_stage/old"; fi
        mv "$ext_stage/new" "$ext_dir"
    fi

[private]
[script('bash')]
_restart-services:
    set -eu
    if command -v systemctl >/dev/null 2>&1; then
        for unit in mekugi-web.service mekugi-connector.service mekugi-turn-bridge.service; do
            if systemctl --user is-active --quiet "$unit" 2>/dev/null; then
                systemctl --user restart "$unit"
            fi
        done
    elif [ "$(uname -s)" = "Darwin" ] && command -v launchctl >/dev/null 2>&1; then
        uid=$(id -u)
        for label in com.mekugi.web com.mekugi.connector; do
            if launchctl print "gui/$uid/$label" >/dev/null 2>&1; then
                launchctl kickstart -k "gui/$uid/$label"
            fi
        done
    fi

[private]
[script('bash')]
_install-built: _install-files
    set -eu
    {{ install_bin }}
    PATH="$dir:$PATH" "$dir/mekugi" server restart --if-idle
    status=$(PATH="$dir:$PATH" "$dir/mekugi" server status 2>/dev/null || true)
    running_turns=$(printf '%s\n' "$status" | sed -n 's/^runningTurns: //p')
    active_admissions=$(printf '%s\n' "$status" | sed -n 's/^activeAdmissions: //p')
    if [ "${running_turns:-0}" -gt 0 ] 2>/dev/null || [ "${active_admissions:-0}" -gt 0 ] 2>/dev/null; then
        printf 'mekugi: %s running turn(s), %s active admission(s); skipping service restart (run `just install-restart` when ready)\n' \
            "${running_turns:-0}" "${active_admissions:-0}" >&2
        exit 0
    fi
    {{ just }} --justfile {{ quote(justfile()) }} _restart-services

# Install mekugi, native runtime and extensions into ~/.local and restart if idle.
install: _build-install _install-built

# Install mekugi, native runtime and extensions into ~/.local and restart immediately.
install-restart: _build-install _install-files && _restart-services
    {{ install_bin }}; PATH="$dir:$PATH" "$dir/mekugi" server restart

# Rebuild the embedded UI and Go binary, then restart only the WebUI user service.
[script('bash')]
install-webui: webui
    set -eu
    {{ install_bin }}
    mkdir -p "$dir"
    stage=$(mktemp -d "$dir/.mekugi-install.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    go build -trimpath -ldflags='-s -w' -o "$stage/" {{ go_commands }}
    mv -f "$stage/mekugi" "$dir/mekugi"
    systemctl --user restart mekugi-web.service

# Remove installed mekugi, native runtime and extension files from ~/.local.
uninstall:
    {{ install_bin }}; for file in mekugi {{ native_files }} {{ native_data }}; do rm -f "$dir/$file"; done
    {{ install_ext_dir }}; rm -rf "$ext_dir"

# Freeze the installed runtime for Harbor without rebuilding or starting inference.
[script('bash')]
harbor-bundle *args:
    set -eu
    {{ install_bin }}
    "$HOME/.cache/mekugi-harbor/venv/bin/mekugi-harbor" bundle --runtime-dir "$dir" --output "$HOME/.cache/mekugi-harbor/runtime.tar.gz" "$@"

# Check the Harbor adapter and bundle on Linux without Docker or a login.
harbor-test:
    {{ just }} _test-env env -u MEKUGI_HARBOR_DOCKER_TEST LITELLM_LOCAL_MODEL_COST_MAP=True \
        uv run --isolated --no-project --python 3.12 \
        --with-editable './benchmarks/harbor[bundle]' --with pytest==9.1.1 \
        python -m pytest -q -rs benchmarks/harbor/tests/test_integration.py

# Verify Go workspace imports and package layout.
workspace-check:
    {{ workspace }} check

# Check Markdown links, heading anchors, and Mekugi doc guards across repository docs.
docs-check:
    {{ workspace }} docs-check

# Report user-facing feat commits since the last README.md and docs/guide/ updates.
docs-drift *args:
    python3 scripts/docs_drift.py "$@"

# Check or regenerate README gallery screenshots against reviewed Storybook sources.
[script('sh')]
[working-directory('mekugi-webui/app')]
readme-gallery mode='check' *flags:
    set -eu
    mode={{ quote(mode) }}
    case "$mode" in
        check)
            bun run scripts/readme-gallery.mjs check
            ;;
        update)
            if [ ! -L node_modules ]; then
                bun install --frozen-lockfile --offline --no-progress --no-summary
            fi
            bun -e 'import { existsSync } from "node:fs"; import { chromium } from "playwright"; const p = chromium.executablePath(); if (!existsSync(p)) { console.error("Missing Playwright Chromium at " + p + ". Run `bunx playwright install chromium` first."); process.exit(1); }'
            bun run scripts/readme-gallery.mjs update {{ flags }}
            ;;
        *)
            printf 'Usage: just readme-gallery [check|update] [--book <dir>]\n' >&2
            exit 2
            ;;
    esac

# Forward integration options and check argv as supplied.
integrate +args:
    {{ workspace }} integrate "$@"

# Pass native build options directly; Cargo selectors go after --.
build-native *args:
    {{ just }} _test-env python3 runtime/build.py build "$@"

# Type-check native Rust crates (default: fork runtime crates; Cargo selectors go after --).
check-native *args:
    {{ just }} _test-env python3 runtime/build.py check "$@"

# Stage native runtime and run regression or --lib-test/--bin-test/--integration-test batches (Cargo selectors go after --).
test-native *args:
    {{ just }} _test-env python3 runtime/build.py test "$@"

# Build and archive the native runtime tarball (supports --reuse-staged).
package-native *args:
    {{ just }} _test-env python3 runtime/build.py package "$@"

# Plain Go builds and tests can run without the browser bundle.
[working-directory('mekugi-webui/app')]
webui: _webui-deps
    {{ tool_output }} bun run --silent build --config vite.embed.ts

# Run WebUI unit tests, svelte-check, lint, and format checks in parallel.
[script('bash')]
[working-directory('mekugi-webui/app')]
webui-check: _webui-deps
    set -euo pipefail
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    compact={{ quote(compact) }}
    (rc=0; bun test >"$tmp/test.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/test.rc") &
    (rc=0; bun run --silent check >"$tmp/check.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/check.rc") &
    (rc=0; bun run --silent lint >"$tmp/lint.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/lint.rc") &
    (rc=0; bun run --silent format:check >"$tmp/fmt.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/fmt.rc") &
    wait
    status=0
    for name in test check lint fmt; do
        rc=$(cat "$tmp/$name.rc")
        if [ "$rc" -ne 0 ]; then
            cat "$tmp/$name.out" >&2
            status=$rc
        fi
    done
    if [ "$status" -ne 0 ]; then
        exit "$status"
    fi
    if [ -z "$compact" ]; then
        for name in test check lint fmt; do
            if [ -s "$tmp/$name.out" ]; then
                cat "$tmp/$name.out"
            fi
        done
        exit 0
    fi
    if ! grep -q 'svelte-check found 0 errors and 0 warnings' "$tmp/check.out"; then
        cat "$tmp/check.out"
    fi
    summary=$(awk '
        /^[[:space:]]*[0-9]+ pass$/ { pass = $1 }
        /^[[:space:]]*[0-9]+ skip$/ { skip = $1 }
        /^Ran [0-9]+ tests? across / { ran = $0 }
        END {
            if (ran != "" && pass != "") {
                sub(/^Ran [0-9]+ tests? /, "", ran)
                if (skip != "" && skip + 0 > 0) {
                    printf "WebUI: %s passed, %s skipped %s\n", pass, skip, ran
                } else {
                    printf "WebUI: %s passed %s\n", pass, ran
                }
            }
        }
    ' "$tmp/test.out")
    if [ -n "$summary" ]; then
        printf '%s\n' "$summary"
    else
        cat "$tmp/test.out"
    fi

# Render stories against the pinned Chromium installed for browser acceptance.
[working-directory('mekugi-webui/app')]
webui-story-check: _webui-deps
    {{ tool_output }} bun run --silent test:stories

# Check or explicitly capture reviewed WebUI story screenshots.
[script('sh')]
[working-directory('mekugi-webui/app')]
webui-story-visuals mode='check' images='' *flags:
    set -eu
    mode={{ quote(mode) }}
    images={{ quote(images) }}
    if [ "$mode" != inputs ] && [ ! -L node_modules ]; then
        bun install --frozen-lockfile --offline --no-progress --no-summary
    fi
    if [ "$mode" = update ]; then
        bun -e 'import { existsSync } from "node:fs"; import { chromium } from "playwright"; const p = chromium.executablePath(); if (!existsSync(p)) { console.error("Missing Playwright Chromium at " + p + ". Run `bunx playwright install chromium` first."); process.exit(1); }'
    fi
    bun run scripts/story-visuals.mjs "$mode" "$images" {{ flags }}

# Format WebUI source files in place.
[working-directory('mekugi-webui/app')]
webui-fmt: _webui-deps
    {{ tool_output }} bun run --silent format

[working-directory('mekugi-webui/app')]
_webui-deps:
    bun install --frozen-lockfile --no-progress --no-summary

# Diagnostic build, with symbols and the same optimized code as production.
mekugi-pprof:
    go build -trimpath -tags pprof -o bin/mekugi-pprof ./mekugi-tui/apps/mekugi/cmd/mekugi

# Real terminal preview with an isolated, scripted local Responses provider.
[script('bash')]
preview-native-ui:
    set -eu
    for native_file in {{ native_files }}; do
        if [ ! -x "bin/native/$native_file" ]; then
            printf 'Native runtime not staged; run just build-native first (%s missing).\n' "$native_file" >&2
            exit 1
        fi
    done
    preview_bin=$(mktemp -d)
    trap 'rm -rf "$preview_bin"' EXIT
    preview_welcome=$(awk '
        /^## / { if (preview) exit; preview = ($0 == "## Preview the terminal UI") }
        !preview { next }
        /^($|## |- )/ { if (line != "") print line; line = $0; if (line == "") print ""; next }
        { sub(/^ +/, ""); line = line (line == "" ? "" : " ") $0 }
        END { if (line != "") print line }' docs/contributing/development.md)
    test -n "$preview_welcome"
    {{ just }} _test-env go build -trimpath \
        -ldflags="-s -w -X \"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession.previewWelcome=$preview_welcome\"" \
        -o "$preview_bin/" {{ go_commands }}
    {{ just }} _test-env go test -trimpath -c -o "$preview_bin/walkthrough" {{ launch }}
    preview_test=TestNativeUIWalkthrough
    if [ "$("$preview_bin/walkthrough" -test.list "^$preview_test$")" != "$preview_test" ]; then
        printf 'Missing native terminal preview: %s\n' "$preview_test" >&2
        exit 1
    fi
    PATH="$PWD/bin/native:$PATH" MEKUGI_PREVIEW_BINARY="$preview_bin/mekugi" \
        {{ just }} _test-env "$preview_bin/walkthrough" -test.run "^$preview_test$"

# Verify Gemini WebChannel, account, speech and upload handling offline.
test-gemini-transport:
    bun internal/gemini/gemini-web-test.ts
    bun internal/gemini/transport.test.ts

# Real-turn smoke test against a running Gemini preview app-server (checks binary hashes, live reasoning/tools, reload parity, and rollout).
preview-gemini-smoke *args:
    bun scripts/preview-gemini-smoke.ts "$@"

# Check that upstream imports leave retired Codex surfaces out of Mekugi.
check:
    python3 scripts/check_pruned.py

# Check the SMT models and counterexamples with Z3.
formal-check:
    ./formal/invariants/run_all.sh

# Run path-scoped verification for files changed since base (supports --dry-run).
affected base='origin/main' *args:
    python3 scripts/affected.py --just {{ just }} "$@"

# Defaults to all workspace packages. Otherwise pass packages and go test flags.
test *args='./...': workspace-check
    MEKUGI_E2E_MODEL="${MEKUGI_E2E_MODEL-gpt-6-luna}" {{ just }} _test-env {{ go_test }} -parallel=32 "$@"

# Build the WebUI and check renders plus browser and terminal behavior with the native runtime.
test-browser: webui _test-browser-built

# Build the WebUI and check renders with a scripted peer; no native runtime needed.
test-browser-renders: webui _test-browser-renders-built

# Release CI already built the bundle embedded in the packaged binary.
[private]
[script('bash')]
_test-browser-built: _test-browser-renders-built
    set -euo pipefail
    runtime_dir=${MEKUGI_NATIVE_RUNTIME_DIR-}
    if [ -n "$runtime_dir" ]; then
        if [ ! -d "$runtime_dir" ]; then
            printf 'MEKUGI_NATIVE_RUNTIME_DIR does not exist: %s\n' "$runtime_dir" >&2
            exit 1
        fi
        runtime_dir=$(cd "$runtime_dir" && pwd -P)
        for file in {{ native_files }}; do
            if [ ! -x "$runtime_dir/$file" ] || [ ! -s "$runtime_dir/$file" ]; then
                printf 'Missing or non-executable native runtime binary in MEKUGI_NATIVE_RUNTIME_DIR (%s): %s\n' "$runtime_dir" "$file" >&2
                exit 1
            fi
        done
        if [ ! -s "$runtime_dir/mekugi-models.json" ]; then
            printf 'Missing native runtime file in MEKUGI_NATIVE_RUNTIME_DIR (%s): mekugi-models.json\n' "$runtime_dir" >&2
            exit 1
        fi
    else
        python3 runtime/build.py build --profile dev-small >/dev/null
        runtime_dir="$PWD/bin/native"
    fi
    PATH="$runtime_dir:$PATH" MEKUGI_TEST_WEBUI_BROWSER=1 {{ just }} _test-browser-pass {{ launch }} \
        TestDetailLinksAndReferenceThroughNativeBrowser \
        TestContextResetThroughNativeBrowser \
        TestWaitingEditsAndPermissionsThroughNativeBrowser \
        TestNestedNativeToolsCaptureShellEditsOnExit \
        TestShellGuardBrowserAndTerminalNativeCodex \
        TestAsyncQuestionOptionThroughNativeBrowser

[private]
_test-browser-renders-built:
    test -s mekugi-webui/dist/app/index.html || { echo 'Missing built WebUI: mekugi-webui/dist/app/index.html' >&2; exit 1; }
    MEKUGI_TEST_WEBUI_BROWSER=1 {{ just }} _test-browser-pass ./mekugi-webui \
        TestBrowserAsyncQuestions \
        TestBrowserCommandTargetNavigation \
        TestBrowserDictation \
        TestBrowserEditReceipts \
        TestBrowserFleet \
        TestBrowserAgentRoster \
        TestBrowserMarkdownImages \
        TestBrowserThreadCards \
        TestBrowserHookTrust \
        TestBrowserLiveDiff \
        TestBrowserPermissionReconnect \
        TestBrowserSessionRenderMatrix

[private]
[script('bash')]
_test-browser-pass package +tests:
    set -euo pipefail
    package=$1
    shift
    pattern=$(IFS='|'; printf '^(%s)$' "$*")
    log=$(mktemp)
    trap 'rm -f "$log"' EXIT
    RTK='' {{ just }} test "$package" -tags=codex_e2e \
        -count=1 -run "$pattern" -v 2>&1 | tee "$log"
    for name do
        if ! grep -Eq "^--- PASS: ${name} \(" "$log"; then
            printf 'Required browser acceptance test did not pass: %s\n' "$name" >&2
            exit 1
        fi
    done

# Managed runtime against isolated local mocks.
[script('sh')]
test-host:
    set -eu
    {{ just }} _test-env mekugi-app-server --version
    set -- TestAuthNativeCodex \
        TestAppServerSteerAndQueueNativeCodex \
        TestAppServerNativeMRunAndPTY \
        TestAppServerNativeLoadedSkills \
        TestNestedNativeToolsCaptureShellEditsOnExit \
        TestAppServerNativeHookedShellGuard \
        TestAppServerNativeDashCommandDetails \
        TestAppServerNativeShellMovedWorkspace \
        TestAppServerNativeSandboxCommandDetails \
        TestAppServerResumeNativeCodex \
        TestComposerPickersNativeCodexE2E \
        TestNativeApprovalDenialSameTurnCodexE2E \
        TestAppServerBTWNativeCodexE2E \
        TestAppServerOneoffNativeCodexE2E \
        TestAppServerSessionTitleManualNativeCodexE2E
    pattern=$(IFS='|'; printf '^(%s)$' "$*")
    if ! available=$({{ just }} _test-env go test -trimpath -tags=codex_e2e {{ launch }} -list "$pattern"); then
        printf '%s\n' "$available"
        exit 1
    fi
    for name do
        printf '%s\n' "$available" | grep -Fxq "$name" || { printf 'Missing host acceptance test: %s\n' "$name" >&2; exit 1; }
    done
    {{ just }} test {{ launch }} -run "$pattern" -tags=codex_e2e -count=1 -v

# Run golangci-lint and deadcode checks across the Go workspace.
[script('sh')]
lint: workspace-check
    set -eu
    unset BASH_ENV
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    (rc=0; golangci-lint run --allow-serial-runners ./... >"$tmp/gl.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/gl.rc") &
    (rc=0; deadcode -f='{{{{range .Funcs}}{{{{printf "%s.%s\n" $.Path .Name}}{{{{end}}' ./... >"$tmp/dc.raw" 2>"$tmp/dc.err" || rc=$?; echo "$rc" >"$tmp/dc.rc") &
    (rc=0; deadcode -test ./... >"$tmp/dct.out" 2>"$tmp/dct.err" || rc=$?; echo "$rc" >"$tmp/dct.rc") &
    wait
    gl_rc=$(cat "$tmp/gl.rc")
    if [ -s "$tmp/gl.out" ]; then cat "$tmp/gl.out"; fi
    if [ "$gl_rc" -ne 0 ]; then exit "$gl_rc"; fi
    dc_rc=$(cat "$tmp/dc.rc")
    if [ "$dc_rc" -ne 0 ]; then cat "$tmp/dc.err" >&2; exit "$dc_rc"; fi
    findings=$(awk 'FILENAME == ARGV[1] { allowed[$0] = 1; next } /^github.com\/mekugi-harness\/mekugi\/mekugi-tui\/testsupport\// { next } NF && !($0 in allowed)' .deadcode-allowlist "$tmp/dc.raw")
    if [ -n "$findings" ]; then printf '%s\n' "$findings"; exit 1; fi
    dct_rc=$(cat "$tmp/dct.rc")
    if [ "$dct_rc" -ne 0 ]; then cat "$tmp/dct.err" >&2; exit "$dct_rc"; fi
    if [ -s "$tmp/dct.out" ]; then cat "$tmp/dct.out"; exit 1; fi

# Compare rendered output. Mismatches leave .txt.new candidates.
test-ui-snapshots packages='@snapshots' pattern='^TestUISnapshot':
    if [ "$1" = @snapshots ] && [ "$2" = '^TestUISnapshot' ] && [ -z "${MEKUGI_STAGED_SNAPSHOT_CHANGED_PATHS-}" ]; then export MEKUGI_VERIFY_SNAPSHOT_COVERAGE=1; fi; {{ just }} _test-env {{ go_test }} ./mekugi-tui/testsupport/uisnapshot/... "$1" -run "TestSnapshot|$2" -count=1

# Check or explicitly refresh the Storybook assets exported by reviewed TUI tests.
[script('sh')]
terminal-story-frames mode='check':
    set -eu
    mode={{ quote(mode) }}
    case "$mode" in check|update) ;; *) echo "Use check or update" >&2; exit 2;; esac
    export_dir=$(mktemp -d)
    trap 'rm -rf -- "$export_dir"' EXIT
    mkdir "$export_dir/raw" "$export_dir/expected"
    env -u MEKUGI_STAGED_SNAPSHOT_CHANGED_PATHS \
        MEKUGI_TERMINAL_CATALOG_ROOT="$PWD" \
        MEKUGI_TERMINAL_CATALOG_DIR="$export_dir/raw" \
        MEKUGI_TERMINAL_STORY_DIR="$export_dir/expected" \
        just test-ui-snapshots
    target=mekugi-webui/app/stories/terminal
    bun run "$target/collect.mjs" "$export_dir/raw" "$export_dir/expected/catalog.json"
    changed=0
    for file in catalog.json shell-dark.json shell-light.json shell-terminal.json image-preview.json; do
        if [ "$mode" = update ]; then
            cp "$export_dir/expected/$file" "$target/$file"
        elif ! cmp -s "$export_dir/expected/$file" "$target/$file"; then
            printf 'Stale renderer-exported Storybook asset: %s\n' "$target/$file" >&2
            changed=1
        fi
    done
    if [ "$changed" -eq 1 ]; then
        printf 'Review `just terminal-story-frames update`, then stage the exported files.\n' >&2
        exit 1
    fi

# Replace baselines for the selected snapshot tests.
update-ui-snapshots packages='@snapshots' pattern='^TestUISnapshot':
    {{ just }} _test-env env MEKUGI_UPDATE_UI_SNAPSHOTS=1 {{ go_test }} "$1" -run "$2" -count=1

# Do not let an active Mekugi session or ad-hoc build/linker overrides taint tests or caches.
[no-cd]
[script('sh')]
_test-env +command:
    set -eu
    clean_path=$(printf '%s:' "$PATH" | awk -v RS=: -v ORS=: '
        ($0 == "" || ($0 != ENVIRON["CODEX_SHELL_GUARD_VCS_DIR"] && $0 != ENVIRON["CODEX_SHELL_GUARD_SUDO_DIR"]))
    ' | sed 's/:$//')
    if [ "${RUSTC_WRAPPER+set}" = set ] && [ -z "$RUSTC_WRAPPER" ]; then
        unset RUSTC_WRAPPER
    fi
    exec env -u BASH_ENV -u COLORFGBG -u CODEX_THREAD_ID -u CODEX_ROLLOUT_TRACE_ROOT \
        -u CODEX_SHELL_GUARD_SOCKET -u CODEX_SHELL_GUARD_VCS_DIR -u CODEX_SHELL_GUARD_SUDO_DIR \
        -u CODEX_SHELL_GUARD_SUDO_COMMAND -u MEKUGI_AX_OUTPUT \
        -u MEKUGI_UPDATE_UI_SNAPSHOTS \
        -u LIBRARY_PATH -u LD_LIBRARY_PATH -u DYLD_LIBRARY_PATH -u DYLD_FALLBACK_LIBRARY_PATH \
        -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET_DIR \
        -u CARGO_INCREMENTAL -u CARGO_BUILD_INCREMENTAL \
        TMPDIR="$(cd "${TMPDIR:-/tmp}" && pwd -P)" PATH="$clean_path" "$@"

# Rust maintenance excludes upstream clients and SDKs.
fmt:
    python3 scripts/format.py

# Check formatting for Rust, justfile, and maintained Python scripts without editing.
fmt-check:
    python3 scripts/format.py --check

# Run cargo clippy --fix --allow-dirty (pass -p <crate> to scope).
fix *args:
    {{ just }} _test-env python3 runtime/build.py clippy --fix --allow-dirty "$@"

# Run cargo clippy with workspace target-dir and profile (pass -p <crate> to scope).
clippy *args:
    {{ just }} _test-env python3 runtime/build.py clippy "$@"

# Run cargo nextest with workspace target-dir and local profile (pass -p <crate> or filters).
test-rust *args:
    {{ just }} _test-env python3 runtime/build.py nextest "$@"

# Render the embedded agy profile from the native Code Mode catalog.
write-agy-agent:
    MEKUGI_WRITE_AGY_AGENT=1 {{ just }} check-agy-agent

# Compare the checked-in profile with the current template and tool contracts.
check-agy-agent:
    {{ just }} test-native -- -p codex-app-server --bin mekugi-app-server -- agy_agent_matches_mcp_catalog

# Regenerate codex-rs/core/config.schema.json.
[working-directory('codex-rs')]
write-config-schema:
    {{ just }} _test-env env OPENSSL_STATIC=1 cargo run {{ cargo_quiet }} --profile dev-small -p codex-config-schema --bin codex-write-config-schema

# Regenerate native protocol artifacts without either SDK.
[working-directory('codex-rs')]
write-app-server-schema *args:
    {{ just }} _test-env env OPENSSL_STATIC=1 python3 app-server-protocol/scripts/write_schema_fixtures.py "$@"

# Regenerate hook event JSON schemas.
[working-directory('codex-rs')]
write-hooks-schema:
    {{ just }} _test-env env OPENSSL_STATIC=1 cargo run {{ cargo_quiet }} --profile dev-small -p codex-hooks --bin write_hooks_schema_fixtures
