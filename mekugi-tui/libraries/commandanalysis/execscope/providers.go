package execscope

import (
	"path/filepath"
	"strings"
	"time"
)

const Budget = 400 * time.Millisecond
const SourceLimit = 1 << 20

// Interpreter names literal interpreter input.
type Interpreter struct {
	Identity  string
	Arguments []string
	Directory string
	Stdin     string
}

type execProviderInput struct {
	cwd      string
	deadline time.Time
}

type execProviderResult struct {
	scope []Entry
	open  bool
}

func readSource(input Interpreter, read func(string) (string, string)) (source, script string, argv []string, reason string) {
	python := strings.HasPrefix(input.Identity, "python")
	options := true
	for i := 0; i < len(input.Arguments); i++ {
		arg := input.Arguments[i]
		if options && (arg == "-c" && python || !python && (arg == "-e" || arg == "--eval" || arg == "-p" || arg == "--print")) {
			if i+1 < len(input.Arguments) {
				return input.Arguments[i+1], "", append([]string{"-c"}, input.Arguments[i+2:]...), ""
			}
			return "", "", nil, "missing interpreter source"
		}
		if options && !python && (strings.HasPrefix(arg, "--eval=") || strings.HasPrefix(arg, "--print=")) {
			_, value, _ := strings.Cut(arg, "=")
			return value, "", nil, ""
		}
		if options && (arg == "-m" && python || arg == "--require" || arg == "-r" || arg == "--import" || arg == "--loader") {
			return "", "", nil, "interpreter loader is not inspected"
		}
		if arg == "-" {
			return input.Stdin, "", append([]string{"-"}, input.Arguments[i+1:]...), ""
		}
		if python && options && arg == "--" {
			options = false
			continue
		}
		if python && options && (arg == "-W" || arg == "-X" || arg == "--check-hash-based-pycs") {
			i++
			continue
		}
		if options && (strings.HasPrefix(arg, "-") || (input.Identity == "deno" || input.Identity == "bun") && arg == "run") {
			continue
		}
		if !filepath.IsAbs(arg) {
			if !filepath.IsAbs(input.Directory) {
				return "", "", nil, "interpreter working directory unavailable"
			}
			arg = filepath.Join(input.Directory, arg)
		}
		source, reason = read(arg)
		return source, arg, input.Arguments[i:], reason
	}
	if input.Stdin != "" {
		return input.Stdin, "", []string{""}, ""
	}
	return "", "", nil, "interpreter source is not literal"
}

func execProviderFiles(paths []string, tree bool) Entry {
	entry := Entry{Kind: File, Through: true}
	if tree {
		entry.Kind, entry.Through = Tree, false
	}
	for _, path := range paths {
		if path != "" {
			entry.Operands = append(entry.Operands, Operand{Path: path})
		}
	}
	return entry
}
