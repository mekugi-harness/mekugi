package main

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

func workspaceFixture(t *testing.T) {
	t.Helper()
	t.Chdir(t.TempDir())
	writeWorkspaceSource(t, "go.mod", "module "+prefix+"\n\ngo 1.27.0\n")
	for _, root := range goRoots {
		if err := os.Mkdir(root, 0700); err != nil {
			t.Fatal(err)
		}
	}
}

func TestWorkspaceRunErrors(t *testing.T) {
	workspaceFixture(t)
	for _, args := range [][]string{nil, {"unknown"}, {"run"}, {"test"}, {"run", filepath.Join(t.TempDir(), "missing-command")}, {"test", filepath.Join(t.TempDir(), "missing-command")}} {
		if err := run(args); err == nil {
			t.Fatalf("run(%q) succeeded", args)
		}
	}
	executable, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("MEKUGI_WORKSPACE_EXIT_FIXTURE", "1")
	for _, mode := range []string{"run", "test"} {
		err = run([]string{mode, executable, "-test.run=^TestWorkspaceRunnerExitFixture$"})
		if exit, ok := errors.AsType[*exec.ExitError](err); !ok || exit.ExitCode() != 7 {
			t.Fatalf("%s child error=%v, want exit 7", mode, err)
		}
	}
}

func TestWorkspaceRunnerExitFixture(t *testing.T) {
	if os.Getenv("MEKUGI_WORKSPACE_EXIT_FIXTURE") == "1" {
		os.Exit(7)
	}
}
