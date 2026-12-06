set quiet
set positional-arguments
export CODEX_REPO_ROOT := justfile_directory()

just := quote(just_executable())
workspace := 'go run -trimpath ./mekugi-tui/apps/mekugi/cmd/workspace'
go_commands := './mekugi-tui/apps/mekugi/cmd/mekugi'
launch := './mekugi-tui/apps/mekugi/internal/launch'
native_files := 'mekugi-app-server codex-code-mode-host' + if os() == 'linux' { ' bwrap' } else { '' }
go_bin := 'dir=$(go env GOBIN); if [ -z "$dir" ]; then dir=$(go env GOPATH); dir=${dir%%:*}/bin; fi'
rtk := env('RTK', shell('command -v rtk >/dev/null && printf rtk || :'))
compact := if env('RTK', '1') == '' { '' } else { '1' }
tool_output := if rtk == '' { '' } else { rtk + ' err' }
test_mode := if compact == '' { 'run' } else { 'test' }
go_test := workspace + ' ' + test_mode + ' go test -trimpath'

[private]
default:
    {{ just }} --list

# Check imports and build the Go workspace, without building browser assets.
build: workspace-check
    go build -trimpath -ldflags='-s -w' ./...

# Stage the client, embedded browser UI and native runtime in bin/.
build-binaries: webui build
    go build -trimpath -ldflags='-s -w' -o bin/ {{ go_commands }}
    python3 runtime/build.py build --output bin

[private]
[script('bash')]
_install-files: workspace-check webui build-native
    set -eu
    go install -trimpath -ldflags='-s -w' {{ go_commands }}
    {{ go_bin }}
    stage=$(mktemp -d "$dir/.mekugi-install.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    for file in {{ native_files }}; do
        install -m 755 "bin/native/$file" "$stage/$file"
    done
    install -m 644 bin/native/mekugi-models.json "$stage/"
    for file in {{ native_files }} mekugi-models.json; do
        mv -f "$stage/$file" "$dir/$file"
    done

install: _install-files
    {{ go_bin }}; PATH="$dir:$PATH" "$dir/mekugi" server restart --if-idle

install-restart: _install-files
    {{ go_bin }}; PATH="$dir:$PATH" "$dir/mekugi" server restart

uninstall:
    go clean -i {{ go_commands }}
    {{ go_bin }}; for file in {{ native_files }} mekugi-models.json; do rm -f "$dir/$file"; done

workspace-check:
    {{ workspace }} check

docs-check:
    {{ workspace }} docs-check

# Forward integration options and check argv as supplied.
integrate +args:
    {{ workspace }} integrate "$@"

# Pass native build options directly; Cargo selectors go after --.
build-native *args:
    python3 runtime/build.py build "$@"

check-native *args:
    {{ just }} _test-env python3 runtime/build.py check "$@"

test-native *args:
    {{ just }} _test-env python3 runtime/build.py test "$@"

package-native *args:
    python3 runtime/build.py package "$@"

# Plain Go builds and tests can run without the browser bundle.
[working-directory('mekugi-webui/app')]
webui: _webui-deps
    {{ tool_output }} bun run --silent build

[script('bash')]
[working-directory('mekugi-webui/app')]
webui-check: _webui-deps
    set -euo pipefail
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    compact={{ quote(compact) }}
    if [ -n "$compact" ]; then
        test_cmd=(bun run --silent test)
    else
        test_cmd=(bun test)
    fi
    (rc=0; "${test_cmd[@]}" >"$tmp/test.out" 2>&1 || rc=$?; echo "$rc" >"$tmp/test.rc") &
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

# Run path-scoped verification for files changed since base (supports --dry-run).
affected base='origin/main' *args:
    python3 scripts/affected.py --just {{ just }} "$@"

# Fast local verification: lint, docs, WebUI, Go/Python tests, UI snapshots, and built CLI/HTTP smoke check.
[script('bash')]
verify: webui-check webui docs-check lint test-ui-snapshots
    set -euo pipefail
    {{ just }} test ./...
    {{ just }} test ./... -tags=codex_e2e -run '^$'
    python3 -m unittest scripts/test_affected.py scripts/test_native_maintenance.py
    tmp=$(mktemp -d)
    trap 'if [ -n "${web_pid-}" ]; then kill "$web_pid" 2>/dev/null || true; wait "$web_pid" 2>/dev/null || true; fi; rm -rf "$tmp"' EXIT
    {{ just }} _test-env go build -trimpath -o "$tmp/mekugi" {{ go_commands }}
    "$tmp/mekugi" web --help 2>&1 | grep -q -- '-listen'
    "$tmp/mekugi" web --listen 127.0.0.1:0 >"$tmp/web.out" 2>"$tmp/web.err" &
    web_pid=$!
    url=""
    for _ in $(seq 1 50); do
        if grep -q '^Web UI listening on http://' "$tmp/web.err"; then
            url=$(sed -n 's/^Web UI listening on //p' "$tmp/web.err" | head -n 1)
            break
        fi
        if ! kill -0 "$web_pid" 2>/dev/null; then
            cat "$tmp/web.err" >&2
            exit 1
        fi
        sleep 0.1
    done
    if [ -z "$url" ]; then
        printf 'verify: mekugi web did not become ready\n' >&2
        cat "$tmp/web.err" >&2
        exit 1
    fi
    html=$(curl -fsS --max-time 5 "$url/")
    if ! printf '%s' "$html" | grep -q '<title>Mekugi</title>'; then
        printf 'verify: unexpected web UI HTML from %s\n' "$url" >&2
        exit 1
    fi
    kill "$web_pid"
    wait "$web_pid"
    web_pid=""
    printf 'Smoke: mekugi web served embedded UI at %s\n' "$url"

# Defaults to all workspace packages. Otherwise pass packages and go test flags.
test *args='./...': workspace-check
    MEKUGI_E2E_MODEL="${MEKUGI_E2E_MODEL-gpt-6-luna}" {{ just }} _test-env {{ go_test }} -parallel=32 "$@"

# Check built WebUI renders plus browser and terminal behavior with the native runtime.
test-browser: test-browser-renders
    MEKUGI_TEST_WEBUI_BROWSER=1 {{ just }} _test-browser-pass {{ launch }} \
        TestDetailLinksAndReferenceThroughNativeBrowser \
        TestWaitingEditsAndPermissionsThroughNativeBrowser \
        TestShellGuardBrowserAndTerminalNativeCodex \
        TestAsyncQuestionOptionThroughNativeBrowser

# Check built WebUI renders with a scripted peer; no native runtime needed.
test-browser-renders:
    MEKUGI_TEST_WEBUI_BROWSER=1 {{ just }} _test-browser-pass ./mekugi-webui \
        TestBrowserAsyncQuestions \
        TestBrowserCommandTargetNavigation \
        TestBrowserLiveDiff \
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
    set -- TestAppServerSteerAndQueueNativeCodex \
        TestAppServerNativeMRunAndPTY \
        TestAppServerNativeLoadedSkills \
        TestNestedNativeToolsExecuteWithoutChangeCapture \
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

# Replace baselines for the selected snapshot tests.
update-ui-snapshots packages='@snapshots' pattern='^TestUISnapshot':
    {{ just }} _test-env env MEKUGI_UPDATE_UI_SNAPSHOTS=1 {{ go_test }} "$1" -run "$2" -count=1

# Do not let an active Mekugi session intercept tests or taint the test cache.
[script('sh')]
_test-env +command:
    set -eu
    clean_path=$(printf '%s:' "$PATH" | awk -v RS=: -v ORS=: '
        ($0 == "" || ($0 != ENVIRON["CODEX_SHELL_GUARD_VCS_DIR"] && $0 != ENVIRON["CODEX_SHELL_GUARD_SUDO_DIR"]))
    ' | sed 's/:$//')
    exec env -u BASH_ENV -u COLORFGBG -u CODEX_THREAD_ID -u CODEX_ROLLOUT_TRACE_ROOT \
        -u CODEX_SHELL_GUARD_SOCKET -u CODEX_SHELL_GUARD_VCS_DIR -u CODEX_SHELL_GUARD_SUDO_DIR \
        -u CODEX_SHELL_GUARD_SUDO_COMMAND -u MEKUGI_AX_OUTPUT -u MEKUGI_BASE_URL \
        -u MEKUGI_CONTROL_SOCKET \
        -u MEKUGI_UPDATE_UI_SNAPSHOTS \
        TMPDIR="$(cd "${TMPDIR:-/tmp}" && pwd -P)" PATH="$clean_path" "$@"

# Rust maintenance excludes upstream clients and SDKs.
fmt:
    python3 scripts/format.py

fmt-check:
    python3 scripts/format.py --check

fix *args:
    {{ just }} _test-env python3 runtime/build.py clippy --fix --tests --allow-dirty "$@"

clippy *args:
    {{ just }} _test-env python3 runtime/build.py clippy --tests "$@"

test-rust *args:
    {{ just }} _test-env python3 runtime/build.py nextest "$@"

[working-directory('codex-rs')]
write-config-schema:
    cargo run -p codex-config-schema --bin codex-write-config-schema

# Regenerate native protocol artifacts without either SDK.
[working-directory('codex-rs')]
write-app-server-schema *args:
    python3 app-server-protocol/scripts/write_schema_fixtures.py "$@"

[working-directory('codex-rs')]
write-hooks-schema:
    cargo run -p codex-hooks --bin write_hooks_schema_fixtures
