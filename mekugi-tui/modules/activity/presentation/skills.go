package presentation

import (
	"path/filepath"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/commandanalysis/shellsyntax"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/commandargs"
	"mvdan.cc/sh/v3/syntax"
)

// Source: internal/router/live_activity_skills.go:12:133@[ebde9ad5].
type SkillSet []string

func (s SkillSet) With(names ...string) SkillSet {
	for _, name := range names {
		if !slices.Contains(s, name) {
			s = append(s, name)
		}
	}
	return s
}

// SkillReadNames identifies skill reads confirmed by a successful shell exit.
// A successful && chain confirms its steps. A plain sequence only confirms
// its last statement. In either case, earlier calls must return to the shell.
func SkillReadNames(source string) []string {
	program, err := syntax.NewParser().Parse(strings.NewReader(source), "")
	if err != nil || len(program.Stmts) == 0 {
		return nil
	}
	last := len(program.Stmts) - 1
	for _, earlier := range program.Stmts[:last] {
		if !skillReadReturnsToShell(source, earlier) {
			return nil
		}
	}
	chain := shellsyntax.Sequence(program.Stmts[last:])
	for _, earlier := range chain[:len(chain)-1] {
		if !skillReadReturnsToShell(source, earlier) {
			return nil
		}
	}
	var names SkillSet
	for _, stmt := range chain {
		names = names.With(skillReadStatement(stmt)...)
	}
	return names
}

func skillReadReturnsToShell(source string, stmt *syntax.Stmt) bool {
	argv, ok := shellsyntax.PatternCall(source, stmt)
	if !ok {
		return false
	}
	switch argv[0] {
	case "cat", "cd", "false", "find", "git", "grep", "ls", "mcat", "pwd", "rg", "sed", "skills-mgr", "true":
		return true
	default:
		return false
	}
}

func skillReadStatement(stmt *syntax.Stmt) []string {
	if script, ok := shellsyntax.ShellScript(stmt); ok {
		return SkillReadNames(script)
	}
	argv, ok := shellsyntax.PatternCall("", stmt)
	if !ok || len(argv) < 2 {
		return nil
	}
	var paths []string
	switch argv[0] {
	case "skills-mgr":
		if argv[1] == "get" && len(argv) >= 3 {
			name, _, _ := strings.Cut(argv[2], "/")
			if name != "" && !strings.HasPrefix(name, "-") {
				return []string{name}
			}
		}
	case "cat":
		paths = argv[1:]
	case "mcat":
		specs, _, err := commandargs.ParseReadBundleSource(argv[1:])
		if err == nil {
			for _, spec := range specs {
				paths = append(paths, spec.Path)
			}
		}
	}
	var names SkillSet
	for _, path := range paths {
		if dir := filepath.Dir(path); filepath.Base(path) == "SKILL.md" && dir != "." {
			names = names.With(filepath.Base(dir))
		}
	}
	return names
}
