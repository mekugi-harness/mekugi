package main

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// installJustFixture reads the repository recipes through a testdata symlink
// so Go's test cache tracks edits, then routes workspace calls to this binary.
func installJustFixture(t *testing.T) string {
	t.Helper()
	recipes, err := os.ReadFile("testdata/justfile")
	if err != nil {
		t.Fatal(err)
	}
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	realGo, err := exec.LookPath("go")
	if err != nil {
		t.Fatal(err)
	}
	bin := t.TempDir()
	t.Setenv("MEKUGI_JUST_FIXTURE", executable)
	t.Setenv("MEKUGI_JUST_REAL_GO", realGo)
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	path := filepath.Join(bin, "go")
	writeWorkspaceSource(t, path, `#!/bin/sh
if [ "${1-} ${2-} ${3-}" = "run -trimpath ./mekugi-tui/apps/mekugi/cmd/workspace" ]; then
    shift 3
    exec "$MEKUGI_JUST_FIXTURE" -test.run=^TestJustWorkspaceFixture$ -- "$@"
fi
exec "$MEKUGI_JUST_REAL_GO" "$@"
`)
	if err := os.Chmod(path, 0700); err != nil {
		t.Fatal(err)
	}
	return string(recipes)
}

func TestJustValidationOutput(t *testing.T) {
	recipes := installJustFixture(t)
	workspaceFixture(t)
	writeWorkspaceSource(t, "justfile", recipes)
	writeWorkspaceSource(t, ".deadcode-allowlist", "")
	writeWorkspaceSource(t, "mekugi-tui/testsupport/uisnapshot/fixture.go", "package uisnapshot\n")
	writeWorkspaceSource(t, "mekugi-tui/libraries/fixture/empty/fixture.go", "package empty\n")
	writeWorkspaceSource(t, "mekugi-tui/libraries/fixture/fixture_test.go", `package fixture
import ("fmt"; "strings"; "testing")
func TestPassingNoise(t *testing.T) {
 for range 11000 { t.Log(strings.Repeat("x", 1024)) }
}
func TestPassingStdout(t *testing.T) {
 for range 11000 { fmt.Println(strings.Repeat("y", 1024)) }
}
func TestNestedFailure(t *testing.T) {
 t.Run("subtest with spaces", func(t *testing.T) { t.Fatal("nested failure") })
}
func TestFailure(t *testing.T) {
 fmt.Print("ok  \tgithub.com/mekugi-harness/mekugi/inner\t0.004s\n")
 fmt.Print("--- FAIL: TestFake';echo (0.00s)\nFAIL\tgithub.com/mekugi-harness/mekugi/invalid;echo\t0.001s\n")
 fmt.Print("diagnostic start\nok  \tgithub.com/mekugi-harness/mekugi/mekugi-tui/libraries/fixture\tuseful diagnostic\ndiagnostic end\n")
 t.Fatal("actionable failure after noisy passing test")
}
`)
	writeWorkspaceSource(t, "mekugi-tui/libraries/other/other_test.go", `package other
import "testing"
func TestOtherFailure(t *testing.T) { t.Fatal("another package") }
`)
	bin := t.TempDir()
	for name, script := range map[string]string{
		"rtk":           "echo 'unexpected RTK filtering' >&2; exit 99\n",
		"golangci-lint": "case \" $* \" in *' --allow-serial-runners '*) ;; *) echo 'missing serial locking' >&2; exit 98;; esac\nprintf 'fixture.go:3: S1003: use strings.Contains (staticcheck)\\n'; exit 7\n",
		"deadcode":      "exit 0\n",
	} {
		path := filepath.Join(bin, name)
		writeWorkspaceSource(t, path, "#!/bin/sh\n"+script)
		if err := os.Chmod(path, 0700); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	for _, rtk := range []string{"rtk", ""} {
		for _, target := range []string{"test", "lint", "test-ui-snapshots", "update-ui-snapshots"} {
			t.Run(target+"/RTK="+rtk, func(t *testing.T) {
				args := []string{target}
				switch target {
				case "test":
					args = append(args, "./mekugi-tui/libraries/fixture/...", "./mekugi-tui/libraries/other", "-count=2", "-run", "PassingNoise|Failure")
				case "test-ui-snapshots", "update-ui-snapshots":
					args = append(args, "./mekugi-tui/libraries/fixture/...", "PassingNoise|Failure")
				}
				t.Setenv("RTK", rtk)
				command := exec.Command("just", args...)
				output, err := command.CombinedOutput()
				if err == nil {
					t.Fatalf("recipe succeeded:\n%s", output)
				}
				if target == "test" {
					var hints []string
					for line := range strings.Lines(string(output)) {
						if strings.HasPrefix(line, "just test ") {
							hints = append(hints, line)
						}
					}
					want := "just test ./mekugi-tui/libraries/fixture -run '^(TestFailure|TestNestedFailure)$' -count=1\n" +
						"just test ./mekugi-tui/libraries/other -run '^(TestOtherFailure)$' -count=1\n"
					if rtk == "" {
						want = ""
					}
					if strings.Join(hints, "") != want {
						t.Fatalf("unexpected focused commands for RTK=%q:\n%.10000s", rtk, output)
					}
				}
				want := "fixture.go:3: S1003"
				if target != "lint" {
					want = "actionable failure after noisy passing test"
					if !bytes.Contains(output, []byte("FAIL\t"+prefix+"/mekugi-tui/libraries/fixture")) || !bytes.Contains(output, []byte("diagnostic start\nok  \t"+prefix+"/mekugi-tui/libraries/fixture\tuseful diagnostic\ndiagnostic end\n")) {
						t.Fatalf("missing package outcome:\n%s", output)
					}
				}
				if !bytes.Contains(output, []byte(want)) || bytes.Contains(output, []byte("unexpected RTK")) || len(output) > 10000 {
					t.Fatalf("incomplete or unbounded diagnostics (%d bytes):\n%.10000s", len(output), output)
				}
			})
		}
	}
	for _, rtk := range []string{"rtk", ""} {
		t.Setenv("RTK", rtk)
		command := exec.Command("just", "test", "./mekugi-tui/libraries/fixture/...", "-count=1", "-run", "Passing")
		output, err := command.CombinedOutput()
		compact := bytes.Contains(output, []byte("Go packages: 1 passed, 1 without tests")) && !bytes.Contains(output, []byte("ok  \t")) && !bytes.Contains(output, []byte("?   \t"))
		native := bytes.Contains(output, []byte("ok  \t"+prefix+"/mekugi-tui/libraries/fixture")) && bytes.Contains(output, []byte("[no test files]"))
		if err != nil || (rtk != "" && !compact) || (rtk == "" && !native) || len(output) > 300 {
			t.Fatalf("passing noisy package lost its outcome: RTK=%q error=%v\n%.10000s", rtk, err, output)
		}
	}
}

func TestJustWebUICheckOutput(t *testing.T) {
	recipes := installJustFixture(t)
	t.Chdir(t.TempDir())
	writeWorkspaceSource(t, "justfile", recipes)
	writeWorkspaceSource(t, "mekugi-webui/app/package.json", "{}\n")
	bin := t.TempDir()
	for name, script := range map[string]string{
		"rtk": "echo 'unexpected RTK filtering' >&2; exit 99\n",
		"bun": `case "$*" in
"install --frozen-lockfile --no-progress --no-summary")
    exit 0
    ;;
"run --silent test")
    if [ "${FAKE_BUN_FAIL-}" = "test" ]; then
        printf '(fail) broken render\nactionable webui failure\n' >&2
        exit 1
    fi
    printf 'bun test v1.4.5\n\n 161 pass\n 0 fail\nRan 161 tests across 16 files. [1.23s]\n'
    ;;
"test")
    if [ "${FAKE_BUN_FAIL-}" = "test" ]; then
        printf '(fail) broken render\nactionable webui failure\n' >&2
        exit 1
    fi
    printf 'bun test v1.4.5\n(pass) noisy passing test\n 161 pass\n 0 fail\nRan 161 tests across 16 files. [1.23s]\n'
    ;;
"run --silent check")
    if [ "${FAKE_BUN_WARN-}" = "1" ]; then
        printf 'svelte-check found 0 errors and 2 warnings\nwarn: unused css\n'
        exit 0
    fi
    printf '✓ No type errors\nsvelte-check found 0 errors and 0 warnings\n'
    ;;
"run --silent lint")
    if [ "${FAKE_BUN_FAIL-}" = "lint" ]; then
        printf 'src/App.svelte:1:1 lint violation\n' >&2
        exit 1
    fi
    printf 'Found 0 warnings and 0 errors.\n'
    ;;
"run --silent format:check")
    printf 'All matched files use the correct format.\n'
    ;;
*)
    printf 'unexpected bun args: %s\n' "$*" >&2
    exit 97
    ;;
esac
`,
	} {
		path := filepath.Join(bin, name)
		writeWorkspaceSource(t, path, "#!/bin/sh\n"+script)
		if err := os.Chmod(path, 0700); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))

	t.Run("compact pass", func(t *testing.T) {
		t.Setenv("RTK", "rtk")
		output, err := exec.Command("just", "webui-check").CombinedOutput()
		if err != nil {
			t.Fatalf("webui-check failed: %v\n%s", err, output)
		}
		if string(output) != "WebUI: 161 passed across 16 files. [1.23s]\n" {
			t.Fatalf("unexpected compact output: %q", output)
		}
	})

	t.Run("raw pass", func(t *testing.T) {
		t.Setenv("RTK", "")
		output, err := exec.Command("just", "webui-check").CombinedOutput()
		if err != nil {
			t.Fatalf("raw webui-check failed: %v\n%s", err, output)
		}
		if !bytes.Contains(output, []byte("(pass) noisy passing test")) ||
			!bytes.Contains(output, []byte("Found 0 warnings and 0 errors.")) {
			t.Fatalf("expected raw output, got:\n%s", output)
		}
	})

	t.Run("compact preserves svelte-check warnings", func(t *testing.T) {
		t.Setenv("RTK", "rtk")
		t.Setenv("FAKE_BUN_WARN", "1")
		output, err := exec.Command("just", "webui-check").CombinedOutput()
		if err != nil {
			t.Fatalf("webui-check failed: %v\n%s", err, output)
		}
		if !bytes.Contains(output, []byte("warn: unused css")) ||
			!bytes.Contains(output, []byte("WebUI: 161 passed across 16 files. [1.23s]")) {
			t.Fatalf("expected warning + summary, got:\n%s", output)
		}
	})

	for _, failKind := range []string{"test", "lint"} {
		for _, rtk := range []string{"rtk", ""} {
			t.Run("fail/"+failKind+"/RTK="+rtk, func(t *testing.T) {
				t.Setenv("RTK", rtk)
				t.Setenv("FAKE_BUN_FAIL", failKind)
				output, err := exec.Command("just", "webui-check").CombinedOutput()
				if err == nil {
					t.Fatalf("expected failure, got success:\n%s", output)
				}
				want := "actionable webui failure"
				if failKind == "lint" {
					want = "src/App.svelte:1:1 lint violation"
				}
				if !bytes.Contains(output, []byte(want)) || bytes.Contains(output, []byte("unexpected RTK")) {
					t.Fatalf("missing failure diagnostic:\n%s", output)
				}
			})
		}
	}
}

func TestJustTestArguments(t *testing.T) {
	recipes := installJustFixture(t)
	t.Chdir(t.TempDir())
	writeWorkspaceSource(t, "justfile", recipes)
	t.Setenv("RTK", "")
	t.Setenv("MEKUGI_JUST_PRINT_ARGS", "1")
	args := []string{"./mekugi-tui/libraries/fixture", "-run", "^FocusedOwner$",
		"-ldflags=-X example.test.version=test version", "-count=1"}
	command := exec.Command("just", append([]string{"test"}, args...)...)
	output, err := command.CombinedOutput()
	if err != nil {
		t.Fatalf("recipe: %v\n%s", err, output)
	}
	var want bytes.Buffer
	for _, arg := range append([]string{"run", "go", "test", "-trimpath", "-parallel=32"}, args...) {
		fmt.Fprintf(&want, "<%s>\n", arg)
	}
	if !bytes.Equal(output, want.Bytes()) {
		t.Fatalf("unexpected argv:\n%s\nwant:\n%s", output, &want)
	}
}

func TestJustSnapshotCoverage(t *testing.T) {
	recipes := installJustFixture(t)
	workspaceFixture(t)
	writeWorkspaceSource(t, "justfile", recipes)
	writeWorkspaceSource(t, "mekugi-tui/testsupport/uisnapshot/fixture.go", "package uisnapshot\n")
	writeWorkspaceSource(t, "mekugi-tui/libraries/fixture/testdata/snapshots/covered.txt", "covered\n")
	orphan := "mekugi-tui/libraries/fixture/testdata/snapshots/orphan.txt"
	writeWorkspaceSource(t, orphan, "orphan\n")
	writeWorkspaceSource(t, "mekugi-tui/libraries/fixture/snapshot_test.go", `package fixture
import ("os"; "path/filepath"; "testing")
func TestUISnapshotCovered(t *testing.T) {
	visits := os.Getenv("MEKUGI_SNAPSHOT_VISITS")
	if visits == "" {
		return
	}
	path, err := filepath.Abs("testdata/snapshots/covered.txt")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(visits, "visit-covered"), []byte(path), 0o600); err != nil {
		t.Fatal(err)
	}
}
`)
	for _, rtk := range []string{"rtk", ""} {
		t.Run("orphan/RTK="+rtk, func(t *testing.T) {
			t.Setenv("RTK", rtk)
			output, err := exec.Command("just", "test-ui-snapshots").CombinedOutput()
			if err == nil {
				t.Fatalf("expected orphan baseline failure, got success:\n%s", output)
			}
			if !bytes.Contains(output, []byte("orphaned UI snapshot baselines not asserted by any test")) ||
				!bytes.Contains(output, []byte(orphan)) ||
				bytes.Contains(output, []byte("covered.txt")) {
				t.Fatalf("unexpected orphan failure output:\n%s", output)
			}
		})
	}
	if err := os.Remove(orphan); err != nil {
		t.Fatal(err)
	}
	for _, rtk := range []string{"rtk", ""} {
		t.Run("covered/RTK="+rtk, func(t *testing.T) {
			t.Setenv("RTK", rtk)
			output, err := exec.Command("just", "test-ui-snapshots").CombinedOutput()
			if err != nil {
				t.Fatalf("expected covered snapshot run to pass: %v\n%s", err, output)
			}
			compact := bytes.Contains(output, []byte("Go packages: 1 passed, 1 without tests"))
			native := bytes.Contains(output, []byte("ok  \t"+prefix+"/mekugi-tui/libraries/fixture"))
			if (rtk != "" && !compact) || (rtk == "" && !native) {
				t.Fatalf("unexpected output for RTK=%q:\n%s", rtk, output)
			}
		})
	}
}

func TestJustTestBrowserRuntimeStaging(t *testing.T) {
	recipes := installJustFixture(t)
	workspaceFixture(t)
	dir, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	writeWorkspaceSource(t, "justfile", recipes)
	writeWorkspaceSource(t, "runtime/build.py", "# stub\n")

	bin := t.TempDir()
	buildLog := filepath.Join(t.TempDir(), "build.log")
	pathLog := filepath.Join(t.TempDir(), "path.log")

	const index = "mekugi-webui/dist/app/index.html"
	writeWorkspaceSource(t, "mekugi-webui/app/package.json", "{}\n")
	bunStub := filepath.Join(bin, "bun")
	writeWorkspaceSource(t, bunStub, `#!/bin/sh
set -eu
case "$*" in
install*) ;;
"run --silent build --config vite.embed.ts")
    mkdir -p ../dist/app
    echo built > ../dist/app/index.html
    ;;
*) exit 1 ;;
esac
`)
	if err := os.Chmod(bunStub, 0700); err != nil {
		t.Fatal(err)
	}

	pythonStub := filepath.Join(bin, "python3")
	writeWorkspaceSource(t, pythonStub, `#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_BUILD_LOG"
mkdir -p bin/native
printf 'staged\n' > bin/native/mekugi-app-server
`)
	if err := os.Chmod(pythonStub, 0700); err != nil {
		t.Fatal(err)
	}

	// Record PATH and simulate passing the browser tests selected by the recipe.
	realFakeGo, err := exec.LookPath("go")
	if err != nil {
		t.Fatal(err)
	}
	goWrapper := filepath.Join(bin, "go")
	writeWorkspaceSource(t, goWrapper, `#!/bin/sh
case "$*" in
*" -tags=codex_e2e "*)
    test -s mekugi-webui/dist/app/index.html || exit 1
    printf '%s\n' "$PATH" >> "$FAKE_PATH_LOG"
    while [ "$#" -gt 1 ] && [ "$1" != -run ]; do
        shift
    done
    case "${2-}" in
    '^('*')$') names=${2#'^('}; names=${names%')$'} ;;
    *) printf 'Expected an anchored browser test list after -run\n' >&2; exit 1 ;;
    esac
    printf '%s\n' "$names" | tr '|' '\n' | while IFS= read -r name; do
        printf -- '--- PASS: %s (0.00s)\n' "$name"
    done
    exit 0
    ;;
esac
exec "$FAKE_PREV_GO" "$@"
`)
	if err := os.Chmod(goWrapper, 0700); err != nil {
		t.Fatal(err)
	}

	t.Setenv("FAKE_BUILD_LOG", buildLog)
	t.Setenv("FAKE_PATH_LOG", pathLog)
	t.Setenv("FAKE_PREV_GO", realFakeGo)
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))

	t.Setenv("RTK", "")

	t.Run("renders build assets without staging the native runtime", func(t *testing.T) {
		t.Setenv("FAKE_PATH_LOG", filepath.Join(t.TempDir(), "renders.log"))
		output, err := exec.Command("just", "test-browser-renders").CombinedOutput()
		if err != nil {
			t.Fatalf("test-browser-renders failed: %v\n%s", err, output)
		}
		if _, err := os.Stat(buildLog); !os.IsNotExist(err) {
			t.Fatal("render checks must not build the native runtime")
		}
		if err := os.Remove(index); err != nil {
			t.Fatal(err)
		}
	})

	t.Run("missing release bundle fails before launching browser tests", func(t *testing.T) {
		output, err := exec.Command("just", "_test-browser-built").CombinedOutput()
		if err == nil || !bytes.Contains(output, []byte("Missing built WebUI")) {
			t.Fatalf("expected missing WebUI error, got %v\n%s", err, output)
		}
		if _, err := os.Stat(pathLog); !os.IsNotExist(err) {
			t.Fatal("browser tests ran without assets")
		}
	})

	t.Run("default stages dev-small runtime onto front of PATH", func(t *testing.T) {
		t.Setenv("MEKUGI_NATIVE_RUNTIME_DIR", "")
		output, err := exec.Command("just", "test-browser").CombinedOutput()
		if err != nil {
			t.Fatalf("test-browser failed: %v\n%s", err, output)
		}
		builds, err := os.ReadFile(buildLog)
		if err != nil {
			t.Fatalf("read build log: %v", err)
		}
		if strings.TrimSpace(string(builds)) != "runtime/build.py build --profile dev-small" {
			t.Fatalf("unexpected build args: %q", string(builds))
		}
		paths, err := os.ReadFile(pathLog)
		if err != nil {
			t.Fatalf("read path log: %v", err)
		}
		lines := strings.Split(strings.TrimSpace(string(paths)), "\n")
		if len(lines) != 2 {
			t.Fatalf("expected 2 browser passes, got %d: %q", len(lines), string(paths))
		}
		wantPrefix := filepath.Join(dir, "bin", "native") + string(os.PathListSeparator)
		if !strings.HasPrefix(lines[1], wantPrefix) {
			t.Fatalf("native browser pass PATH = %q, want prefix %q", lines[1], wantPrefix)
		}
	})

	t.Run("MEKUGI_NATIVE_RUNTIME_DIR skips build and prepends directory", func(t *testing.T) {
		_ = os.Remove(buildLog)
		_ = os.Remove(pathLog)
		preStaged := t.TempDir()
		binaries := []string{"mekugi-app-server", "codex-code-mode-host"}
		for _, name := range binaries {
			p := filepath.Join(preStaged, name)
			writeWorkspaceSource(t, p, "#!/bin/sh\n")
			if err := os.Chmod(p, 0700); err != nil {
				t.Fatal(err)
			}
		}
		writeWorkspaceSource(t, filepath.Join(preStaged, "mekugi-models.json"), "{}\n")
		t.Setenv("MEKUGI_NATIVE_RUNTIME_DIR", preStaged)
		writeWorkspaceSource(t, index, "packaged")
		output, err := exec.Command("just", "_test-browser-built").CombinedOutput()
		if err != nil {
			t.Fatalf("test-browser with pre-staged runtime failed: %v\n%s", err, output)
		}
		if got, err := os.ReadFile(index); err != nil || string(got) != "packaged" {
			t.Fatalf("expected packaged WebUI, got %q, %v", got, err)
		}
		if _, err := os.Stat(buildLog); !os.IsNotExist(err) {
			t.Fatalf("expected runtime/build.py to be skipped when MEKUGI_NATIVE_RUNTIME_DIR is set")
		}
		paths, err := os.ReadFile(pathLog)
		if err != nil {
			t.Fatalf("read path log: %v", err)
		}
		lines := strings.Split(strings.TrimSpace(string(paths)), "\n")
		resolvedPreStaged, err := filepath.EvalSymlinks(preStaged)
		if err != nil {
			t.Fatal(err)
		}
		wantPrefix := resolvedPreStaged + string(os.PathListSeparator)
		if len(lines) != 2 || !strings.HasPrefix(lines[1], wantPrefix) {
			t.Fatalf("native browser pass PATH = %q, want prefix %q", lines, wantPrefix)
		}
	})

	t.Run("MEKUGI_NATIVE_RUNTIME_DIR fails when required file is missing", func(t *testing.T) {
		incomplete := t.TempDir()
		t.Setenv("MEKUGI_NATIVE_RUNTIME_DIR", incomplete)
		output, err := exec.Command("just", "test-browser").CombinedOutput()
		if err == nil {
			t.Fatalf("expected failure for incomplete MEKUGI_NATIVE_RUNTIME_DIR:\n%s", output)
		}
		if !bytes.Contains(output, []byte("Missing or non-executable native runtime binary in MEKUGI_NATIVE_RUNTIME_DIR")) {
			t.Fatalf("unexpected error output:\n%s", output)
		}
	})

	t.Run("MEKUGI_NATIVE_RUNTIME_DIR fails when binary is not executable", func(t *testing.T) {
		nonExec := t.TempDir()
		binaries := []string{"mekugi-app-server", "codex-code-mode-host"}
		for _, name := range binaries {
			writeWorkspaceSource(t, filepath.Join(nonExec, name), "#!/bin/sh\n")
		}
		writeWorkspaceSource(t, filepath.Join(nonExec, "mekugi-models.json"), "{}\n")
		t.Setenv("MEKUGI_NATIVE_RUNTIME_DIR", nonExec)
		output, err := exec.Command("just", "test-browser").CombinedOutput()
		if err == nil {
			t.Fatalf("expected failure for non-executable binary in MEKUGI_NATIVE_RUNTIME_DIR:\n%s", output)
		}
		if !bytes.Contains(output, []byte("Missing or non-executable native runtime binary in MEKUGI_NATIVE_RUNTIME_DIR")) {
			t.Fatalf("unexpected error output:\n%s", output)
		}
	})
}

func TestJustSchemaRecipeDenoise(t *testing.T) {
	recipes := installJustFixture(t)
	t.Chdir(t.TempDir())
	writeWorkspaceSource(t, "justfile", recipes)
	if err := os.MkdirAll("codex-rs", 0o755); err != nil {
		t.Fatal(err)
	}
	bin := t.TempDir()
	cargo := filepath.Join(bin, "cargo")
	writeWorkspaceSource(t, cargo, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n")
	if err := os.Chmod(cargo, 0o700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	for _, recipe := range []string{"write-config-schema", "write-hooks-schema"} {
		for _, tc := range []struct {
			name     string
			rtk      string
			wantFlag bool
		}{
			{name: "compact", rtk: "rtk", wantFlag: true},
			{name: "raw", rtk: "", wantFlag: false},
		} {
			t.Run(recipe+"/"+tc.name, func(t *testing.T) {
				t.Setenv("RTK", tc.rtk)
				output, err := exec.Command("just", recipe).CombinedOutput()
				if err != nil {
					t.Fatalf("just %s failed: %v\n%s", recipe, err, output)
				}
				if !bytes.HasPrefix(output, []byte("run\n")) || !bytes.Contains(output, []byte("\n--profile\ndev-small\n")) {
					t.Fatalf("just %s: expected cargo run with dev-small, got %q", recipe, output)
				}
				if bytes.Contains(output, []byte("\n-q\n")) != tc.wantFlag {
					t.Fatalf("just %s (RTK=%q): got %q, want -q=%v", recipe, tc.rtk, output, tc.wantFlag)
				}
			})
		}
	}
}

func TestJustTestEnvAndSchemaSanitization(t *testing.T) {
	recipes := installJustFixture(t)
	t.Chdir(t.TempDir())
	writeWorkspaceSource(t, "justfile", recipes)
	if err := os.MkdirAll("codex-rs/app-server-protocol/scripts", 0o755); err != nil {
		t.Fatal(err)
	}
	bin := t.TempDir()
	probe := `#!/bin/sh
printf 'PWD=%s\nOPENSSL_STATIC=%s\nLIBRARY_PATH=%s\nLD_LIBRARY_PATH=%s\nDYLD_LIBRARY_PATH=%s\nDYLD_FALLBACK_LIBRARY_PATH=%s\nCARGO_TARGET_DIR=%s\nCARGO_BUILD_TARGET_DIR=%s\nCARGO_INCREMENTAL=%s\nCARGO_BUILD_INCREMENTAL=%s\nRUSTC_WRAPPER=%s\n' \
    "$PWD" "${OPENSSL_STATIC-UNSET}" "${LIBRARY_PATH-UNSET}" "${LD_LIBRARY_PATH-UNSET}" \
    "${DYLD_LIBRARY_PATH-UNSET}" "${DYLD_FALLBACK_LIBRARY_PATH-UNSET}" \
    "${CARGO_TARGET_DIR-UNSET}" "${CARGO_BUILD_TARGET_DIR-UNSET}" \
    "${CARGO_INCREMENTAL-UNSET}" "${CARGO_BUILD_INCREMENTAL-UNSET}" \
    "${RUSTC_WRAPPER-UNSET}"
`
	for _, name := range []string{"cargo", "python3"} {
		path := filepath.Join(bin, name)
		writeWorkspaceSource(t, path, probe)
		if err := os.Chmod(path, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	for _, pair := range [][2]string{
		{"LIBRARY_PATH", "/tmp/bad-lib"},
		{"LD_LIBRARY_PATH", "/tmp/bad-ld"},
		{"DYLD_LIBRARY_PATH", "/tmp/bad-dyld"},
		{"DYLD_FALLBACK_LIBRARY_PATH", "/tmp/bad-dyld-fb"},
		{"CARGO_TARGET_DIR", "/tmp/bad-target"},
		{"CARGO_BUILD_TARGET_DIR", "/tmp/bad-build-target"},
		{"CARGO_INCREMENTAL", "1"},
		{"CARGO_BUILD_INCREMENTAL", "true"},
	} {
		t.Setenv(pair[0], pair[1])
	}

	assertStripped := func(t *testing.T, output []byte, wantWrapper string) {
		t.Helper()
		for _, want := range []string{
			"LIBRARY_PATH=UNSET\n",
			"LD_LIBRARY_PATH=UNSET\n",
			"DYLD_LIBRARY_PATH=UNSET\n",
			"DYLD_FALLBACK_LIBRARY_PATH=UNSET\n",
			"CARGO_TARGET_DIR=UNSET\n",
			"CARGO_BUILD_TARGET_DIR=UNSET\n",
			"CARGO_INCREMENTAL=UNSET\n",
			"CARGO_BUILD_INCREMENTAL=UNSET\n",
			"RUSTC_WRAPPER=" + wantWrapper + "\n",
		} {
			if !bytes.Contains(output, []byte(want)) {
				t.Fatalf("missing %q in output:\n%s", want, output)
			}
		}
	}

	t.Run("strips empty RUSTC_WRAPPER and build/linker overrides", func(t *testing.T) {
		t.Setenv("RUSTC_WRAPPER", "")
		output, err := exec.Command("just", "check-native").CombinedOutput()
		if err != nil {
			t.Fatalf("just check-native failed: %v\n%s", err, output)
		}
		assertStripped(t, output, "UNSET")
	})

	t.Run("preserves non-empty RUSTC_WRAPPER", func(t *testing.T) {
		t.Setenv("RUSTC_WRAPPER", "sccache")
		output, err := exec.Command("just", "build-native").CombinedOutput()
		if err != nil {
			t.Fatalf("just build-native failed: %v\n%s", err, output)
		}
		assertStripped(t, output, "sccache")
	})

	for _, recipe := range []string{"write-config-schema", "write-app-server-schema", "write-hooks-schema"} {
		t.Run(recipe, func(t *testing.T) {
			t.Setenv("RUSTC_WRAPPER", "")
			output, err := exec.Command("just", recipe).CombinedOutput()
			if err != nil {
				t.Fatalf("just %s failed: %v\n%s", recipe, err, output)
			}
			assertStripped(t, output, "UNSET")
			if !bytes.Contains(output, []byte("OPENSSL_STATIC=1\n")) {
				t.Fatalf("just %s did not set OPENSSL_STATIC=1:\n%s", recipe, output)
			}
			if !bytes.Contains(output, []byte("/codex-rs\n")) {
				t.Fatalf("just %s did not run inside codex-rs:\n%s", recipe, output)
			}
		})
	}
}

func TestJustWorkspaceFixture(t *testing.T) {
	if os.Getenv("MEKUGI_JUST_FIXTURE") == "" {
		return
	}
	for i, arg := range os.Args {
		if arg == "--" {
			args := os.Args[i+1:]
			if os.Getenv("MEKUGI_JUST_PRINT_ARGS") == "1" {
				if len(args) != 1 || args[0] != "check" {
					for _, arg := range args {
						fmt.Printf("<%s>\n", arg)
					}
				}
			} else {
				os.Args = append([]string{"workspace"}, args...)
				main()
			}
			os.Exit(0)
		}
	}
	t.Fatal("missing workspace arguments")
}
