package execscope

import (
	"context"
	"errors"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/commandanalysis/shellsyntax"
	"mvdan.cc/sh/v3/syntax"
)

// Class orders how much of a command's file effect is known statically.
// A program takes the most open class of its statements.
type Class int

const (
	Neutral Class = iota
	Declared
	Scoped
	Opaque
)

// Operand is an absolute path, or a shell glob expanded read-only at
// capture time.
type Operand struct {
	Path          string
	Glob          bool `json:",omitzero"`
	AbsoluteInput bool `json:",omitzero"`
}

type Kind string

const (
	// File captures each operand path itself.
	File Kind = "file"
	// Tree captures each operand, and every file below it when it is
	// a directory.
	Tree Kind = "tree"
	// Into resolves coreutils destination rules at capture time:
	// each source maps to Dest, or to Dest/basename(source) when Dest is a
	// directory.
	Into Kind = "into"
)

// Entry is one statically derived part of a command's write scope.
// Destinations depend on filesystem state, so they resolve at capture time.
type Entry struct {
	Origin   string `json:",omitempty"`
	Kind     Kind
	Operands []Operand
	Dest     string `json:",omitempty"`
	// DestDir forces directory semantics (-t, or several sources).
	DestDir bool `json:",omitzero"`
	// NoTarget forbids directory semantics (-T).
	NoTarget      bool `json:",omitzero"`
	NoDereference bool `json:",omitzero"`
	// Recursive maps whole source trees to the destination.
	Recursive bool `json:",omitzero"`
	// Sources marks sources as changed too (mv).
	Sources bool `json:",omitzero"`
	// Copies marks targets that receive their source's content (cp, install).
	Copies bool `json:",omitzero"`
	// Backup adds DEST~ style backups written by -b.
	Backup string `json:",omitempty"`
	// Through marks writes that follow an existing symlink to its target.
	Through bool `json:",omitzero"`
}

type Result struct {
	Class  Class
	Labels []string
	Scope  []Entry
	Reason string
	// FallbackDirs are known working directories of writers with unnamed effects.
	FallbackDirs []string
	// Unresolved marks effects without a provable named or fallback scope.
	Unresolved bool
	// Programs are the statements whose effects are not derived, in order.
	Programs []Program
}

// Program names an undeclared statement for effect attribution.
type Program struct {
	Label string
	// Direct marks statements whose targets and content the agent chose:
	// interpreter programs, inline shell, and file operations with operands
	// only known at run time. Other programs are tool-managed.
	Direct bool `json:",omitzero"`
	// VCS marks invocations that may import or discard working-tree content.
	VCS bool `json:",omitzero"`
}

func (p *Result) raise(class Class, reason string) {
	if class > p.Class {
		p.Class = class
	}
	if reason != "" && !strings.Contains(p.Reason, reason) {
		if p.Reason != "" {
			p.Reason += "; "
		}
		p.Reason += reason
	}
}

func (p *Result) label(name string) {
	if !slices.Contains(p.Labels, name) {
		p.Labels = append(p.Labels, name)
	}
}

func (p *Result) add(entry Entry) {
	p.Scope = append(p.Scope, entry)
}

type execShellWalker struct {
	cwd  string
	plan *Result
}

func (w *execShellWalker) opaque(reason string) {
	w.plan.raise(Opaque, reason)
}
func (w *execShellWalker) operand(word *syntax.Word) (Operand, bool) {
	value, glob, ok := shellsyntax.Operand(word)
	if !ok || value == "" {
		return Operand{}, false
	}
	absolute := filepath.IsAbs(value)
	if !filepath.IsAbs(value) {
		if w.cwd == "" {
			return Operand{}, false
		}
		value = filepath.Join(w.cwd, value)
	}
	if !glob {
		value = filepath.Clean(value)
	}
	return Operand{Path: value, Glob: glob, AbsoluteInput: absolute}, true
}

// execDotOperand matches operands whose trailing . or .. names directory
// contents rather than an entry, which destination rules do not model.
func execDotOperand(word *syntax.Word) bool {
	value, _, _ := shellsyntax.Operand(word)
	value = strings.TrimRight(value, "/")
	return value == "." || value == ".." || strings.HasSuffix(value, "/.") || strings.HasSuffix(value, "/..")
}

// shellsyntax.Operand returns a word's literal value, or a filepath.Match pattern
// when unquoted glob characters appear. Quoted text is escaped in patterns.

// shellsyntax.Args returns all words as static strings, for options and scripts.

// shellsyntax.EnvArgs unwraps only literal environment changes that preserve command resolution.

type execOptions struct {
	flags string
	args  string
	long  map[string]execLongOption
}

type execLongOption uint8

const (
	execLongFlag execLongOption = iota
	execLongValue
	// execLongOptional accepts a value only in --name=value form.
	execLongOptional
)

type execParsedOptions struct {
	set      map[string]string
	operands []*syntax.Word
}

func (o execParsedOptions) has(names ...string) bool {
	for _, name := range names {
		if _, ok := o.set[name]; ok {
			return true
		}
	}
	return false
}

func (o execParsedOptions) value(names ...string) (string, bool) {
	for _, name := range names {
		if value, ok := o.set[name]; ok {
			return value, true
		}
	}
	return "", false
}

// parse accepts GNU option permutation. An unknown option fails, because its
// effect on the write scope is unknown.
func (o execOptions) parse(words []*syntax.Word) (execParsedOptions, bool) {
	parsed := execParsedOptions{set: make(map[string]string)}
	for index := 0; index < len(words); index++ {
		word := words[index]
		text, literal := shellsyntax.Literal(word)
		if !literal || text == "-" || !strings.HasPrefix(text, "-") {
			parsed.operands = append(parsed.operands, word)
			continue
		}
		if text == "--" {
			parsed.operands = append(parsed.operands, words[index+1:]...)
			break
		}
		if long, ok := strings.CutPrefix(text, "--"); ok {
			name, value, hasValue := strings.Cut(long, "=")
			kind, known := o.long[name]
			if !known {
				return parsed, false
			}
			switch kind {
			case execLongFlag:
				if hasValue {
					return parsed, false
				}
			case execLongValue:
				if !hasValue {
					if index+1 >= len(words) {
						return parsed, false
					}
					next, ok := shellsyntax.Literal(words[index+1])
					if !ok {
						return parsed, false
					}
					value = next
					index++
				}
			}
			parsed.set["--"+name] = value
			continue
		}
		for offset := 1; offset < len(text); offset++ {
			flag := text[offset : offset+1]
			switch {
			case strings.Contains(o.flags, flag):
				parsed.set["-"+flag] = ""
			case strings.Contains(o.args, flag):
				value := text[offset+1:]
				if value == "" {
					if index+1 >= len(words) {
						return parsed, false
					}
					next, ok := shellsyntax.Literal(words[index+1])
					if !ok {
						return parsed, false
					}
					value = next
					index++
				}
				parsed.set["-"+flag] = value
				offset = len(text)
			default:
				return parsed, false
			}
		}
	}
	return parsed, true
}

var (
	execCopyOptions = execOptions{
		flags: "abdfHilLnPpRrsTuvxDcC",
		args:  "Stmog",
		long: map[string]execLongOption{
			"archive": execLongFlag, "backup": execLongOptional, "force": execLongFlag,
			"interactive": execLongFlag, "link": execLongFlag, "dereference": execLongFlag,
			"no-clobber": execLongFlag, "no-dereference": execLongFlag, "preserve": execLongOptional,
			"no-preserve": execLongValue, "parents": execLongFlag, "recursive": execLongFlag,
			"reflink": execLongOptional, "remove-destination": execLongFlag, "sparse": execLongValue,
			"strip-trailing-slashes": execLongFlag, "symbolic-link": execLongFlag,
			"suffix": execLongValue, "target-directory": execLongValue,
			"no-target-directory": execLongFlag, "update": execLongOptional, "verbose": execLongFlag,
			"one-file-system": execLongFlag, "copy-contents": execLongFlag, "debug": execLongFlag,
			"attributes-only": execLongFlag, "mode": execLongValue, "owner": execLongValue,
			"group": execLongValue, "compare": execLongFlag, "preserve-timestamps": execLongFlag,
			"strip": execLongFlag, "exchange": execLongFlag,
		},
	}
	execRemoveOptions = execOptions{
		flags: "fiIrRdv",
		long: map[string]execLongOption{
			"force": execLongFlag, "interactive": execLongOptional, "one-file-system": execLongFlag,
			"no-preserve-root": execLongFlag, "preserve-root": execLongOptional,
			"recursive": execLongFlag, "dir": execLongFlag, "verbose": execLongFlag,
		},
	}
)

func (w *execShellWalker) operands(words []*syntax.Word) ([]Operand, bool) {
	operands := make([]Operand, 0, len(words))
	for _, word := range words {
		operand, ok := w.operand(word)
		if !ok {
			return nil, false
		}
		operands = append(operands, operand)
	}
	return operands, true
}

// execBackupSuffix returns the simple backup suffix of -b style options. A
// bare -b and numbered or existing control depend on VERSION_CONTROL and on
// backups already present, so they are not modeled.
func execBackupSuffix(options execParsedOptions) (string, bool) {
	if options.has("-b") {
		return "", false
	}
	control, ok := options.value("--backup")
	switch {
	case !ok, control == "none", control == "off":
		return "", true
	case control != "simple" && control != "never":
		return "", false
	}
	if suffix, ok := options.value("-S", "--suffix"); ok && suffix != "" {
		return suffix, true
	}
	return "~", true
}

func (w *execShellWalker) copyLike(identity string, args []*syntax.Word, move bool) {
	options, ok := execCopyOptions.parse(args)
	if !ok {
		w.opaque(identity + " options are not parsed")
		return
	}
	if identity == "install" && options.has("-d", "--directory") {
		return
	}
	if options.has("--parents") {
		// Targets keep each source's spelled relative path, which the
		// absolute operands no longer carry.
		w.opaque(identity + " --parents")
		return
	}
	operands, ok := w.operands(options.operands)
	if !ok {
		w.opaque("dynamic " + identity + " operand")
		return
	}
	if slices.ContainsFunc(options.operands, execDotOperand) {
		w.opaque(identity + " of directory contents")
		return
	}
	backup, ok := execBackupSuffix(options)
	if !ok {
		w.opaque(identity + " backup control is not modeled")
		return
	}
	entry := Entry{
		Kind:      Into,
		NoTarget:  options.has("-T", "--no-target-directory"),
		Recursive: move || options.has("-r", "-R", "-a", "--recursive", "--archive"),
		Sources:   move,
		Copies:    !move,
		Backup:    backup,
		// cp opens an existing destination; install and mv replace it.
		Through: identity == "cp" && !options.has("--remove-destination", "-l", "--link", "-s", "--symbolic-link"),
	}
	if !w.intoTarget(identity, options, operands, &entry) {
		return
	}
	if len(entry.Operands) == 0 {
		w.opaque(identity + " without sources")
		return
	}
	w.plan.raise(Declared, "")
	w.plan.label(identity)
	w.plan.add(entry)
}

func (w *execShellWalker) intoTarget(identity string, options execParsedOptions, operands []Operand, entry *Entry) bool {
	if target, ok := options.value("-t", "--target-directory"); ok {
		operand, ok := w.operand(&syntax.Word{Parts: []syntax.WordPart{&syntax.Lit{Value: target}}})
		if !ok || operand.Glob {
			w.opaque("dynamic target directory")
			return false
		}
		entry.Dest, entry.DestDir, entry.Operands = operand.Path, true, operands
	} else {
		if len(operands) < 2 || operands[len(operands)-1].Glob {
			w.opaque(identity + " without a literal destination")
			return false
		}
		entry.Dest, entry.Operands = operands[len(operands)-1].Path, operands[:len(operands)-1]
		entry.DestDir = len(entry.Operands) > 1
	}
	return true
}

func (w *execShellWalker) remove(args []*syntax.Word) {
	options, ok := execRemoveOptions.parse(args)
	if !ok {
		w.opaque("rm options are not parsed")
		return
	}
	operands, ok := w.operands(options.operands)
	if !ok {
		w.opaque("dynamic rm operand")
		return
	}
	kind := File
	if options.has("-r", "-R", "--recursive") {
		kind = Tree
	}
	w.plan.raise(Declared, "")
	w.plan.label("rm")
	w.plan.add(Entry{Kind: kind, Operands: operands})
}

type sedArguments struct {
	scripts []string
	files   []*syntax.Word
	inPlace bool
	suffix  string
	sandbox bool
}

// sedDialects caches, per resolved sed binary, whether it follows BSD rules.
var sedDialects sync.Map

// bsdSedAt reports whether the sed that name runs follows BSD argument rules.
// GNU sed and BusyBox accept --version; BSD sed rejects it as an unknown
// option. A missing sed writes nothing, so its dialect does not matter.
func bsdSedAt(name string) bool {
	path, err := exec.LookPath(name)
	if err != nil {
		return false
	}
	if bsd, ok := sedDialects.Load(path); ok {
		return bsd.(bool)
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Second)
	defer cancel()
	var exit *exec.ExitError
	bsd := errors.As(exec.CommandContext(ctx, path, "--version").Run(), &exit)
	sedDialects.Store(path, bsd)
	return bsd
}

// gnuSedArguments parses GNU sed arguments. A non-empty reason leaves the
// invocation undeclared.
func gnuSedArguments(args []*syntax.Word) (sedArguments, string) {
	var parsed sedArguments
	for index := 0; index < len(args); index++ {
		text, literal := shellsyntax.Literal(args[index])
		if !literal {
			if len(parsed.scripts) == 0 {
				return parsed, "dynamic sed script"
			}
			parsed.files = append(parsed.files, args[index])
			continue
		}
		switch {
		case text == "--":
			files := args[index+1:]
			if len(parsed.scripts) == 0 && len(files) != 0 {
				script, ok := shellsyntax.Literal(files[0])
				if !ok {
					return parsed, "dynamic sed script"
				}
				parsed.scripts, files = append(parsed.scripts, script), files[1:]
			}
			parsed.files = append(parsed.files, files...)
			index = len(args)
		case text == "-e" || text == "--expression" || text == "-f" || text == "--file" || text == "-l" || text == "--line-length":
			if index+1 >= len(args) {
				return parsed, "sed option without a value"
			}
			value, ok := shellsyntax.Literal(args[index+1])
			if !ok {
				return parsed, "dynamic sed script"
			}
			index++
			switch text {
			case "-e", "--expression":
				parsed.scripts = append(parsed.scripts, value)
			case "-f", "--file":
				return parsed, "sed script file is not inspected"
			}
		case strings.HasPrefix(text, "--expression="):
			parsed.scripts = append(parsed.scripts, strings.TrimPrefix(text, "--expression="))
		case strings.HasPrefix(text, "--file="):
			return parsed, "sed script file is not inspected"
		case text == "--in-place" || strings.HasPrefix(text, "--in-place="):
			parsed.inPlace, parsed.suffix = true, strings.TrimPrefix(strings.TrimPrefix(text, "--in-place"), "=")
		case text == "--sandbox":
			parsed.sandbox = true
		case text == "--follow-symlinks":
			return parsed, "sed --follow-symlinks writes through links"
		case slices.Contains([]string{"-n", "--quiet", "--silent", "-E", "-r", "--regexp-extended", "-s", "--separate", "-u", "--unbuffered", "-z", "--null-data", "--posix", "--debug"}, text):
		case strings.HasPrefix(text, "--"):
			return parsed, "sed option " + text + " is not modeled"
		case strings.HasPrefix(text, "-") && len(text) > 1 && !strings.HasPrefix(text, "--"):
			// Bundled short flags; -i consumes the rest as its suffix.
			for offset := 1; offset < len(text); offset++ {
				switch text[offset] {
				case 'n', 'E', 'r', 's', 'u', 'z':
				case 'i':
					parsed.inPlace, parsed.suffix = true, text[offset+1:]
					offset = len(text)
				case 'e':
					if offset+1 != len(text) || index+1 >= len(args) {
						return parsed, "sed -e without a literal script"
					}
					value, ok := shellsyntax.Literal(args[index+1])
					if !ok {
						return parsed, "dynamic sed script"
					}
					parsed.scripts = append(parsed.scripts, value)
					index++
				default:
					return parsed, "sed options are not parsed"
				}
			}
		default:
			if len(parsed.scripts) == 0 {
				parsed.scripts = append(parsed.scripts, text)
			} else {
				parsed.files = append(parsed.files, args[index])
			}
		}
	}
	return parsed, ""
}

// bsdSedArguments follows BSD sed's getopt("EI:ae:f:i:lnru"): -i and -I always
// take a suffix, attached or as the next word, and options end at the first
// operand. BSD sed has no long options.
func bsdSedArguments(args []*syntax.Word) (sedArguments, string) {
	var parsed sedArguments
	index := 0
	for ; index < len(args); index++ {
		text, literal := shellsyntax.Literal(args[index])
		if !literal || text == "-" || !strings.HasPrefix(text, "-") {
			break
		}
		if text == "--" {
			index++
			break
		}
		for offset := 1; offset < len(text); offset++ {
			switch flag := text[offset]; flag {
			case 'E', 'a', 'l', 'n', 'r', 'u':
			case 'I', 'i', 'e', 'f':
				value := text[offset+1:]
				if value == "" {
					index++
					if index >= len(args) {
						return parsed, "sed option without a value"
					}
					var ok bool
					if value, ok = shellsyntax.Literal(args[index]); !ok {
						return parsed, "dynamic sed script"
					}
				}
				offset = len(text)
				switch flag {
				case 'I', 'i':
					parsed.inPlace, parsed.suffix = true, value
				case 'e':
					parsed.scripts = append(parsed.scripts, value)
				case 'f':
					return parsed, "sed script file is not inspected"
				}
			default:
				return parsed, "sed options are not parsed"
			}
		}
	}
	files := args[index:]
	if len(parsed.scripts) == 0 && len(files) != 0 {
		script, ok := shellsyntax.Literal(files[0])
		if !ok {
			return parsed, "dynamic sed script"
		}
		parsed.scripts, files = []string{script}, files[1:]
	}
	parsed.files = files
	return parsed, ""
}

// sed -i is declared when its script cannot write other files or run
// commands. Arguments follow the dialect of the sed binary that name runs.
func (w *execShellWalker) sed(name string, args []*syntax.Word) {
	bsd := bsdSedAt(name)
	parse := gnuSedArguments
	if bsd {
		parse = bsdSedArguments
	}
	parsed, reason := parse(args)
	if reason != "" {
		w.opaque(reason)
		return
	}
	scripts, files, inPlace, suffix, sandbox := parsed.scripts, parsed.files, parsed.inPlace, parsed.suffix, parsed.sandbox
	writes := false
	for _, script := range scripts {
		scriptWrites, known := sedScriptWrites(script)
		if !known {
			w.opaque("sed script is not parsed")
			return
		}
		writes = writes || scriptWrites
	}
	if writes && !sandbox {
		// A w, W, or e command writes or runs outside the operands.
		if !inPlace {
			w.opaque("sed script writes files")
			return
		}
		w.plan.raise(Scoped, "sed script writes other files")
	}
	if !inPlace {
		return
	}
	operands, ok := w.operands(files)
	if !ok || len(operands) == 0 {
		w.opaque("sed -i without literal files")
		return
	}
	w.plan.raise(Declared, "")
	w.plan.label("sed")
	w.plan.add(Entry{Kind: File, Operands: operands})
	if suffix != "" {
		// BSD sed appends the suffix literally; GNU sed expands *.
		w.addBackups(operands, suffix, !bsd)
	}
}

// addBackups records in-place backup names. With star, a * in the suffix is
// replaced by the original file operand, as in GNU sed and perl.
func (w *execShellWalker) addBackups(operands []Operand, suffix string, star bool) {
	backups := make([]Operand, 0, len(operands))
	for _, operand := range operands {
		path := operand.Path
		name := path + suffix
		if star && strings.Contains(suffix, "*") {
			spelling := path
			if !operand.AbsoluteInput {
				var err error
				spelling, err = filepath.Rel(w.cwd, path)
				if err != nil {
					w.opaque("backup in an unknown directory")
					return
				}
			}
			name = strings.ReplaceAll(suffix, "*", spelling)
			if !filepath.IsAbs(name) {
				name = filepath.Join(w.cwd, name)
			}
		}
		backups = append(backups, Operand{Path: filepath.Clean(name)})
	}
	w.plan.add(Entry{Kind: File, Operands: backups})
}
func sedScriptWrites(script string) (writes, known bool) {
	index := 0
	skipSpace := func() {
		for index < len(script) && strings.ContainsRune(" \t\n;", rune(script[index])) {
			index++
		}
	}
	skipAddress := func() bool {
		for range 2 {
			if index >= len(script) {
				return true
			}
			switch char := script[index]; {
			case char >= '0' && char <= '9':
				for index < len(script) && (script[index] >= '0' && script[index] <= '9' || script[index] == '~') {
					index++
				}
			case char == '$':
				index++
			case char == '/' || char == '\\':
				delimiter := byte('/')
				if char == '\\' {
					if index+1 >= len(script) {
						return false
					}
					delimiter = script[index+1]
					index++
				}
				index++
				for index < len(script) && script[index] != delimiter {
					if script[index] == '\\' {
						index++
					}
					index++
				}
				if index >= len(script) {
					return false
				}
				index++
				for index < len(script) && (script[index] == 'I' || script[index] == 'M') {
					index++
				}
			default:
				return true
			}
			if index < len(script) && script[index] == ',' {
				index++
				continue
			}
			return true
		}
		return true
	}
	readText := func() {
		for index < len(script) && script[index] != '\n' {
			index++
		}
	}
	// GNU sed ends labels at a semicolon too, so later commands stay visible.
	readLabel := func() {
		for index < len(script) && script[index] != '\n' && script[index] != ';' {
			index++
		}
	}
	for {
		skipSpace()
		if index >= len(script) {
			return writes, true
		}
		if !skipAddress() {
			return false, false
		}
		for index < len(script) && (script[index] == ' ' || script[index] == '!') {
			index++
		}
		if index >= len(script) {
			return false, false
		}
		command := script[index]
		index++
		switch command {
		case '{', '}', '=', 'd', 'D', 'g', 'G', 'h', 'H', 'l', 'n', 'N', 'p', 'P', 'x', 'z', 'F':
		case 'q', 'Q', 'L':
			for index < len(script) && script[index] >= '0' && script[index] <= '9' {
				index++
			}
		case ':', 'b', 't', 'T':
			readLabel()
		case '#', 'r', 'R', 'a', 'i', 'c', 'v':
			readText()
		case 'w', 'W', 'e':
			writes = true
			readText()
		case 's', 'y':
			if index >= len(script) {
				return false, false
			}
			delimiter := script[index]
			index++
			for range 2 {
				for index < len(script) && script[index] != delimiter {
					if script[index] == '\\' {
						index++
					}
					index++
				}
				if index >= len(script) {
					return false, false
				}
				index++
			}
			if command == 's' {
				for index < len(script) && strings.ContainsRune("gpiImMe0123456789w", rune(script[index])) {
					if script[index] == 'w' || script[index] == 'e' {
						writes = true
						if script[index] == 'w' {
							readText()
							break
						}
					}
					index++
				}
			}
		default:
			return false, false
		}
	}
}

// perl -pi is declared only for substitution programs. Anything else can
// open, rename, or run arbitrary files.
