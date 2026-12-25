// Command workspace runs contributor tools for the root Go module.
package main

import (
	"bufio"
	"errors"
	"fmt"
	"go/parser"
	"go/token"
	"io"
	"io/fs"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

const prefix = "github.com/mekugi-harness/mekugi"
const tuiPrefix = prefix + "/mekugi-tui"

var goRoots = []string{"internal", "mekugi-tui", "mekugi-webui"}

func main() {
	if err := run(os.Args[1:]); err != nil {
		if status, ok := errors.AsType[*exec.ExitError](err); ok {
			os.Exit(status.ExitCode())
		}
		fmt.Fprintln(os.Stderr, "workspace:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) > 0 && args[0] == "integrate" {
		return integrate(args[1:])
	}
	if len(args) == 0 {
		return errors.New("expected check, docs-check, integrate, run or test COMMAND [ARGS]")
	}
	if args[0] == "docs-check" {
		if len(args) != 1 {
			return errors.New("docs-check accepts no arguments")
		}
		return checkDocs(".")
	}

	if args[0] == "check" {
		return checkImports()
	}
	if (args[0] != "run" && args[0] != "test") || len(args) < 2 {
		return errors.New("expected check, docs-check, integrate, run or test COMMAND [ARGS]")
	}
	expanded, err := expand(args[2:])
	if err != nil {
		return err
	}
	command := exec.Command(args[1], expanded...)
	command.Stdin, command.Stdout, command.Stderr = os.Stdin, os.Stdout, os.Stderr
	execute := (*exec.Cmd).Run
	if args[0] == "test" {
		execute = compactTests
	}
	if os.Getenv("MEKUGI_VERIFY_SNAPSHOT_COVERAGE") == "1" {
		return checkSnapshotCoverage(command, expanded, execute)
	}
	return execute(command)
}

// compactTests consumes non-verbose Go output, which suppresses passing test logs
// and successful package stdout. Stream diagnostics without a cap or log file.
func compactTests(command *exec.Cmd) error {
	command.Stdout = nil
	output, err := command.StdoutPipe()
	if err != nil {
		return err
	}
	if err := command.Start(); err != nil {
		return err
	}
	reader := bufio.NewReader(output)
	packagePass := regexp.MustCompile(`^ok  \t` + regexp.QuoteMeta(prefix) +
		`/[^\t\r\n]+\t([0-9]+\.[0-9]+s|\(cached\))( \[no tests to run\])?\n$`)
	// Test stdout can resemble Go output. Only use these matches for hints,
	// and restrict both substitutions to safe package paths and identifiers.
	testFail := regexp.MustCompile(`^--- FAIL: ((?:Test|Example|Fuzz)[\pL\p{Nd}_]*) \([0-9]+\.[0-9]+s\)\n$`)
	packageFail := regexp.MustCompile(`^FAIL\t` + regexp.QuoteMeta(prefix) +
		`/([\w-][\w.-]*(?:/[\w-][\w.-]*)*)\t[0-9]+\.[0-9]+s(?:\t.*)?\n$`)
	failed := make(map[string]bool)
	passed, empty := 0, 0
	var outcomes, focus []string
	for {
		line, err := reader.ReadString('\n')
		switch {
		case packagePass.MatchString(line):
			passed++
			outcomes = append(outcomes, line)
		case strings.HasPrefix(line, "?   \t"+prefix+"/") && strings.HasSuffix(line, "\t[no test files]\n"):
			empty++
			outcomes = append(outcomes, line)
		default:
			fmt.Fprint(os.Stdout, line)
			if match := testFail.FindStringSubmatch(line); match != nil {
				failed[match[1]] = true
			} else if pkg := packageFail.FindStringSubmatch(line); pkg != nil && len(failed) > 0 {
				names := strings.Join(slices.Sorted(maps.Keys(failed)), "|")
				focus = append(focus, fmt.Sprintf("just test ./%s -run '^(%s)$' -count=1", pkg[1], names))
				clear(failed)
			}
		}
		if err != nil {
			if err != io.EOF {
				return errors.Join(command.Wait(), err)
			}
			break
		}
	}
	err = command.Wait()
	if err != nil {
		// Failed tests can print text resembling package outcomes. Preserve it.
		for _, line := range outcomes {
			fmt.Fprint(os.Stdout, line)
		}
		if len(focus) > 0 {
			fmt.Fprintln(os.Stderr, "Focus failing tests (restore any needed flags and environment)")
			fmt.Fprintln(os.Stderr, strings.Join(focus, "\n"))
		}
		return err
	}
	fmt.Fprintf(os.Stdout, "Go packages: %d passed, %d without tests\n", passed, empty)
	return nil
}

func expand(args []string) ([]string, error) {
	var result []string
	var snapshots []string
	for _, arg := range args {
		if arg == "@snapshots" {
			if snapshots == nil {
				var err error
				snapshots, err = snapshotPackages()
				if err != nil {
					return nil, err
				}
			}
			selected := snapshots
			if changedFile := os.Getenv("MEKUGI_STAGED_SNAPSHOT_CHANGED_PATHS"); changedFile != "" {
				changed, err := os.ReadFile(changedFile)
				if err != nil {
					return nil, err
				}
				selected, err = affectedSnapshotPackages(snapshots, changed)
				if err != nil {
					return nil, err
				}
				fmt.Fprintf(os.Stderr, "UI snapshot packages: %d of %d affected\n", len(selected), len(snapshots))
			}
			result = append(result, selected...)
			continue
		}
		result = append(result, arg)
	}
	return result, nil
}

func checkImports() error {
	var failures []error
	for _, root := range goRoots {
		err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if entry.IsDir() {
				if path != root {
					if strings.HasPrefix(entry.Name(), ".") || entry.Name() == "testdata" || entry.Name() == "vendor" || entry.Name() == "node_modules" || entry.Name() == "dist" {
						return filepath.SkipDir
					}
					if _, err := os.Stat(filepath.Join(path, "go.mod")); err == nil {
						return filepath.SkipDir
					}
				}
				return nil
			}
			if !strings.HasSuffix(path, ".go") || strings.HasSuffix(path, "_test.go") {
				return nil
			}
			file, err := parser.ParseFile(token.NewFileSet(), path, nil, parser.ImportsOnly)
			if err != nil {
				return err
			}
			for _, imported := range file.Imports {
				name, err := strconv.Unquote(imported.Path.Value)
				if err != nil {
					return err
				}
				parts := strings.Split(filepath.ToSlash(filepath.Dir(path)), "/")
				count := 1
				if root == "internal" && len(parts) >= 2 {
					count = 2
				} else if root == "mekugi-tui" && len(parts) >= 2 {
					count = 2
					if parts[1] != "contracts" && len(parts) >= 3 {
						count = 3
					}
				}
				owner := strings.Join(parts[:count], "/")
				pkg, _ := filepath.Rel(owner, filepath.Dir(path))
				if err := allowedImport(owner, filepath.ToSlash(pkg), name); err != nil {
					failures = append(failures, fmt.Errorf("%s: %w", path, err))
				}
			}
			return nil
		})
		if err != nil {
			failures = append(failures, err)
		}
	}
	return errors.Join(failures...)
}

func allowedImport(directory, pkg, imported string) error {
	owner := strings.TrimPrefix(filepath.ToSlash(directory), "mekugi-tui/")
	target := strings.TrimPrefix(imported, prefix+"/")
	local := imported == prefix || target != imported
	target = strings.TrimPrefix(target, "mekugi-tui/")
	deny := func() error { return fmt.Errorf("%s cannot import %s", owner, imported) }
	if strings.HasPrefix(target, "testsupport/") && !strings.HasPrefix(owner, "testsupport/") {
		return deny()
	}
	if strings.HasPrefix(owner, "internal/") {
		if terminalImport(imported) {
			return deny()
		}
		if !local || target == owner || strings.HasPrefix(target, owner+"/") {
			return nil
		}
		allowed := map[string][]string{
			"internal/persistence": {},
			"internal/controlapi":  {},
			"internal/acpbridge":   {"internal/controlapi", "internal/persistence"},
			"internal/connector":   {"internal/acpbridge", "internal/controlapi", "internal/persistence"},
			"internal/headless":    {"internal/controlapi", "internal/persistence", "backends/codex/appserver"},
		}
		if deps, ok := allowed[owner]; ok {
			for _, dep := range deps {
				if target == dep || strings.HasPrefix(target, dep+"/") {
					return nil
				}
			}
			return deny()
		}
		return fmt.Errorf("unrecognized internal workspace owner %q", owner)
	}
	if owner == "apps/mekugi" {
		area, _, _ := strings.Cut(strings.TrimPrefix(pkg, "internal/"), "/")
		neutral := area == "sessioncontrol" || area == "sessionpresentation" || area == "sessionapi"
		if neutral && (terminalImport(imported) || strings.HasPrefix(target, "modules/") && strings.Contains(target, "/terminalview")) {
			return deny()
		}
		if area == "sessionpresentation" && strings.HasPrefix(target, "backends/") ||
			area == "sessionapi" && target == "mekugi-webui" {
			return deny()
		}
		if rest, ok := strings.CutPrefix(target, owner+"/internal/"); ok {
			dependency, _, _ := strings.Cut(rest, "/")
			if neutral && (dependency == "launch" || dependency == "terminalsession") ||
				area == "headless" && dependency == "sessionpresentation" ||
				area == "frontends" && slices.Contains([]string{"composition", "launch"}, dependency) {
				return deny()
			}
		}
		return nil
	}
	if strings.HasPrefix(owner, "apps/") || strings.HasPrefix(owner, "testsupport/") {
		return nil
	}
	if owner == "mekugi-webui" {
		if local || terminalImport(imported) {
			return deny()
		}
		return nil
	}
	if owner == "contracts" {
		if local && target != "contracts" && !strings.HasPrefix(target, "contracts/") {
			return deny()
		}
		return nil
	}
	if strings.HasPrefix(owner, "libraries/") {
		if !local || target == owner || strings.HasPrefix(target, owner+"/") {
			return nil
		}
		allowed := map[string][]string{
			"commandanalysis": {"sourceanalysis", "commandargs"},
			"diffrender":      {"diffmodel", "pathdisplay", "textsanitize"},
			"figureview":      {"terminalui", "textsanitize"},
			"terminalui":      {"diffrender", "pathdisplay", "sourceanalysis", "textsanitize"},
		}
		library, _, _ := strings.Cut(strings.TrimPrefix(target, "libraries/"), "/")
		if strings.HasPrefix(target, "libraries/") && slices.Contains(allowed[strings.TrimPrefix(owner, "libraries/")], library) {
			return nil
		}
		return deny()
	}
	if strings.HasPrefix(owner, "backends/") {
		if local && target != owner && !strings.HasPrefix(target, owner+"/") && !strings.HasPrefix(target, "contracts/") && !strings.HasPrefix(target, "libraries/") {
			return deny()
		}
		return nil
	}
	if strings.HasPrefix(owner, "modules/") {
		if pkg != "." && pkg != "terminalview" && terminalImport(imported) {
			return deny()
		}
		if pkg != "." && pkg != "codexbinding" && pkg != "terminalview" && (target == owner || strings.HasPrefix(target, owner+"/codexbinding") || strings.HasPrefix(target, owner+"/terminalview")) {
			return deny()
		}
		if !local || target == owner || strings.HasPrefix(target, owner+"/") || strings.HasPrefix(target, "contracts/") || strings.HasPrefix(target, "libraries/") {
			return nil
		}
		if pkg == "codexbinding" && target == "backends/codex/binding" {
			return nil
		}
		if strings.HasPrefix(target, "modules/") {
			parts := strings.Split(target, "/")
			if len(parts) < 3 || slices.Contains([]string{"internal", "codexbinding", "terminalview", "presentation"}, parts[2]) {
				return deny()
			}
			return nil // Public packages of sibling feature modules are allowed.
		}
		return deny()
	}
	return fmt.Errorf("unrecognized workspace owner %q", owner)
}

func terminalImport(path string) bool {
	return strings.HasPrefix(path, tuiPrefix+"/libraries/terminalui") ||
		strings.HasPrefix(path, tuiPrefix+"/libraries/diffrender") ||
		strings.HasPrefix(path, "github.com/charmbracelet/") || path == "golang.org/x/term"
}
