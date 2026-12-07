package presentation

// Source: apps/mekugi/internal/router/subagent_tool_display_shell.go:112:280,313:504,539:592@0a356401.

import (
	"slices"
	"strconv"
	"strings"

	markdownsyntax "github.com/mekugi-harness/mekugi/mekugi-tui/libraries/sourceanalysis/markdownsyntax"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/commandanalysis/shellsyntax"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	"mvdan.cc/sh/v3/syntax"
)

// ClassifyShell reports recognized Activity source, including mixed Run neighbors.
// A false result leaves the complete original program available to ShellSource.
func ClassifyShell(script, cwd string) (string, bool) {
	program, err := syntax.NewParser().Parse(strings.NewReader(script), "")
	if err != nil || len(program.Stmts) == 0 {
		return "", false
	}
	if display := sourceWithoutMRun(script, program); display != script {
		if classified, ok := ClassifyShell(display, cwd); ok {
			return classified, true
		}
		return ShellSource(display, cwd), true
	}
	// Error-handling options require one execution segment, but do not hide
	// independently recognizable presentation operations.
	hasSetup := hasShellSetup(program)
	if hasSetup {
		setupProgram := *program
		setupProgram.Stmts = slices.DeleteFunc(shellsyntax.Sequence(program.Stmts), shellsyntax.ShellOptions)
		if len(setupProgram.Stmts) > 0 && !hasShellSetup(&setupProgram) {
			hasSetup = false
			for _, statement := range setupProgram.Stmts {
				display, ok := sourceStatement(script, statement, cwd, nil)
				if !ok || slices.ContainsFunc(activitymodel.ParseOperations(display), func(operation activitymodel.Content) bool { return operation.Verb == "Run" }) {
					hasSetup = true
					break
				}
			}
		}
	}
	// Heredoc bodies may occur after another statement on the same line,
	// outside Stmt.End(). Preserve the whole source rather than slicing them.
	hasHeredoc := false
	syntax.Walk(program, func(node syntax.Node) bool {
		if redirect, ok := node.(*syntax.Redirect); ok && redirect.Hdoc != nil {
			hasHeredoc = true
		}
		return !hasHeredoc
	})
	hasEdit := false
	if hasHeredoc || hasSetup {
		// An inline program sourceStatement would show is its own operation,
		// as an edit is.
		hasEdit = slices.ContainsFunc(shellsyntax.Sequence(program.Stmts), func(statement *syntax.Stmt) bool {
			for {
				inner := shellsyntax.UnwrapMRun(shellsyntax.UnwrapTimeout(statement))
				if inner == statement {
					break
				}
				statement = inner
			}
			projection, _ := shellStatementProjection(statement, false)
			_, ok := projection.display()
			return ok
		})
		syntax.Walk(program, func(node syntax.Node) bool {
			if _, declaration := node.(*syntax.FuncDecl); declaration {
				return false
			}
			if statement, ok := node.(*syntax.Stmt); ok && !hasEdit {
				_, hasEdit = sourceEditStatement(script, shellsyntax.UnwrapTimeout(statement))
				if !hasEdit && hasHeredoc && !hasSetup {
					// A commit's heredoc is its message, not a program.
					_, hasEdit = VCSStatement(statement)
				}
			}
			return !hasEdit
		})
	}
	if (hasHeredoc || hasSetup) && !hasEdit {
		if visible, hidden := visibleCommandSource(script); hidden {
			return ShellSource(visible, cwd), true
		}
		var source strings.Builder
		var timeouts []string
		offset := 0
		for index, statement := range program.Stmts {
			var next *syntax.Stmt
			if index+1 < len(program.Stmts) {
				next = program.Stmts[index+1]
			}
			if display, ok := sourceStatement(script, statement, cwd, next); ok {
				for _, paragraph := range activitymodel.Paragraphs(display) {
					timeouts = append(timeouts, activitymodel.ParseOperation(paragraph).Timeouts...)
				}
				if !hasSetup && display == "" {
					source.WriteString(script[offset:int(statement.Pos().Offset())])
					offset = int(statement.End().Offset())
				}
			}
		}
		if offset == 0 && len(timeouts) == 0 {
			return "", false
		}
		source.WriteString(script[offset:])
		return activitymodel.AddTimeouts("Run\n"+markdownsyntax.SourceFence("bash", strings.Trim(source.String(), "\r\n")), timeouts), true
	}
	type statementDisplay struct {
		display string
		ok      bool
	}
	statements := make([]statementDisplay, len(program.Stmts))
	for index, statement := range program.Stmts {
		var next *syntax.Stmt
		if index+1 < len(program.Stmts) {
			next = program.Stmts[index+1]
		}
		statements[index].display, statements[index].ok = sourceStatement(script, statement, cwd, next)
	}
	var displays []string
	classified := false
	for _, result := range statements {
		classified = classified || result.ok
	}
	for index, statement := range program.Stmts {
		result := statements[index]
		display, ok := result.display, result.ok
		if ok {
			classified = true
			if display == "" {
				continue
			}
		} else {
			start, end := int(statement.Pos().Offset()), sourceStatementDisplayEnd(script, statement)
			source := sourceStatementSource(script, statement)
			if strings.ContainsAny(source, "\r\n") {
				// Retain leading indentation, but not an earlier command on
				// the same line separated by a semicolon.
				lineStart := strings.LastIndex(script[:start], "\n") + 1
				if !hasHeredoc && strings.Trim(script[lineStart:start], " \t") == "" {
					source = script[lineStart:end]
				}
				display = "Run\n" + markdownsyntax.SourceFence("bash", source)
			} else {
				display = "Run " + SourceCode(source)
			}
		}
		displays = append(displays, display)
	}
	// Preserve the complete source and transport headers when there is
	// nothing to classify, rather than splitting an ordinary Run preview.
	if !classified {
		return "", false
	}
	return strings.Join(displays, "\n\n"), true
}

// visibleCommandSource removes internal transport statements from source-only
// fallbacks, including literal shell wrappers. Substitution effects stay literal.
func visibleCommandSource(source string) (string, bool) {
	statements, _, _, ok := shellsyntax.StreamingStatements(source, "")
	if !ok {
		return source, false
	}
	header, _ := shellsyntax.Parse(source)
	var visible []string
	hidden := false
	for _, statement := range shellsyntax.Sequence(statements) {
		original := sourceStatementSource(header.Body, statement)
		inner := sourceUnwrapCommand(statement)
		if call, ok := inner.Cmd.(*syntax.CallExpr); ok && sourceInternalCommand(call) && shellPlainWord(statement) {
			hidden = true
			continue
		}
		if body, wrapped := shellsyntax.ShellScript(inner); wrapped {
			if inner, changed := visibleCommandSource(body); changed {
				original, hidden = inner, true
			}
		}
		visible = append(visible, original)
	}
	if hidden {
		return strings.Join(visible, "\n"), true
	}
	return source, false
}

func sourceWithoutMRun(script string, program *syntax.File) string {
	type span struct{ start, end int }
	var spans []span
	syntax.Walk(program, func(node syntax.Node) bool {
		if _, ok := node.(*syntax.FuncDecl); ok {
			return false
		}
		if statement, ok := node.(*syntax.Stmt); ok {
			for {
				inner := shellsyntax.UnwrapMRun(statement)
				if inner != statement && shellsyntax.ShellOptions(inner) {
					break // mrun executes an external command, not a shell builtin.
				}
				if inner == statement {
					inner = shellsyntax.UnwrapEnv(shellsyntax.UnwrapTimeout(statement))
					if inner == statement {
						break
					}
				} else {
					spans = append(spans, span{int(statement.Cmd.(*syntax.CallExpr).Args[0].Pos().Offset()), int(inner.Cmd.(*syntax.CallExpr).Args[0].Pos().Offset())})
				}
				statement = inner
			}
		}
		_, call := node.(*syntax.CallExpr)
		return !call
	})
	// Deferred heredoc expansions can be visited before earlier-offset siblings.
	slices.SortFunc(spans, func(a, b span) int { return b.start - a.start })
	for _, span := range spans {
		script = script[:span.start] + script[span.end:]
	}
	return script
}

// Heredoc bodies are deferred past Stmt.End(), sometimes past a sibling on
// the same line. Print the owning AST instead of slicing off or borrowing bodies.
func sourceStatementSource(script string, statement *syntax.Stmt) string {
	return shellsyntax.StatementSource(statement, script[int(statement.Pos().Offset()):sourceStatementDisplayEnd(script, statement)])
}

// A statement's End includes its separator. Keep that separator in the
// executed source, but omit a cosmetic trailing semicolon from a per-command
// activity preview. Other terminators (notably &) remain visible.
func sourceStatementDisplayEnd(script string, statement *syntax.Stmt) int {
	end := int(statement.End().Offset())
	offset := int(statement.Semicolon.Offset())
	if statement.Semicolon.IsValid() && offset < len(script) && script[offset] == ';' {
		return offset
	}
	return end
}

func sourceUnwrapCommand(statement *syntax.Stmt) *syntax.Stmt {
	for {
		inner := shellsyntax.UnwrapMRun(shellsyntax.UnwrapEnv(shellsyntax.UnwrapTimeout(statement)))
		if inner == statement {
			return statement
		}
		statement = inner
	}
}

// Recognize only transparent search bounds and executable lookups. Keep their
// complete source, including redirections and guards, rather than implying that
// a pipeline's stages are independent operations.
func sourceStatement(script string, statement *syntax.Stmt, cwd string, next *syntax.Stmt) (result string, recognized bool) {
	original := statement
	timeouts := sourceTimeouts(statement)
	if binary, ok := statement.Cmd.(*syntax.BinaryCmd); ok && binary.Op == syntax.Pipe {
		timeouts = append(sourceTimeouts(binary.X), sourceTimeouts(binary.Y)...)
	}
	defer func() {
		if len(timeouts) == 0 {
			return
		}
		if !recognized {
			source := sourceTimeoutSource(script, original)
			result = "Run\n" + markdownsyntax.SourceFence("bash", source)
			recognized = true
		}
		result = activitymodel.AddTimeouts(result, timeouts)
	}()
	statement = shellsyntax.UnwrapTimeout(statement)
	if statement.Background || statement.Negated || statement.Coprocess || statement.Disown {
		return "", false
	}
	if shellsyntax.ShellOptions(statement) {
		return "", statement == original
	}
	if inner := shellsyntax.UnwrapEnv(statement); inner != statement {
		// env settings belong to an inline program's invocation; keep them.
		// Wrapped shell scripts still show their own statements.
		_, wrapped := shellsyntax.ShellScript(inner)
		if projection, _ := shellStatementProjection(inner, false); shellsyntax.ShellOptions(inner) || projection.Via != "" && !wrapped {
			return "", false
		}
		return sourceStatement(script, inner, cwd, next)
	}
	if inner := shellsyntax.UnwrapMRun(statement); inner != statement {
		if shellsyntax.ShellOptions(inner) {
			return "", false
		}
		return sourceStatement(script, inner, cwd, next)
	}
	if body, ok := shellsyntax.ShellScript(statement); ok {
		display, recognized := ClassifyShell(body, cwd)
		paragraphs := activitymodel.Paragraphs(display)
		if recognized && len(paragraphs) == 1 && activitymodel.ParseOperation(paragraphs[0]).Code == strings.Trim(body, "\r\n") {
			// Setup and heredoc programs must stay whole, including the wrapper.
			innerTimeouts := activitymodel.ParseOperation(paragraphs[0]).Timeouts
			return activitymodel.AddTimeouts("Run\n"+markdownsyntax.SourceFence("bash", sourceStatementSource(script, original)), innerTimeouts), true
		}
		return display, recognized
	}
	if call, ok := statement.Cmd.(*syntax.CallExpr); ok && sourceInternalCommand(call) && shellPlainWord(statement) {
		return "", true
	}
	if display, ok := sourceEditStatement(script, statement); ok {
		return display, true
	}
	if call, ok := VCSStatement(statement); ok {
		return call, true
	}
	if binary, ok := statement.Cmd.(*syntax.BinaryCmd); ok {
		if binary.Op == syntax.AndStmt && len(statement.Redirs) == 0 {
			left, leftOK := sourceStatement(script, binary.X, cwd, binary.Y)
			right, rightOK := sourceStatement(script, binary.Y, cwd, next)
			if leftOK || rightOK {
				if !leftOK {
					left = RunSource(sourceStatementSource(script, binary.X))
				}
				if !rightOK {
					right = RunSource(sourceStatementSource(script, binary.Y))
				}
				return strings.Trim(strings.Join([]string{left, right}, "\n\n"), "\n"), true
			}
		}
		if display, ok := sourcePipedRead(script, statement, binary, cwd); ok {
			return display, true
		}
		argv, ok := sourcePatternCall(script, binary.Y)
		if !ok {
			return "", false
		}
		left, ok := sourceStatement(script, binary.X, cwd, nil)
		if !ok {
			return "", false
		}
		label := ""
		if binary.Op == syntax.Pipe && len(statement.Redirs) == 0 && (strings.HasPrefix(left, "Search ") || strings.HasPrefix(left, "Search\n") || strings.HasPrefix(left, "List ")) {
			filter, search := sourceStatement(script, binary.Y, cwd, nil)
			if sourceSearchFilter(argv) {
				return left, true
			}
			if search && (strings.HasPrefix(filter, "Search ") || strings.HasPrefix(filter, "Search\n")) {
				return left + "\n\n" + filter, true
			}
		}
		if binary.Op == syntax.Pipe && len(statement.Redirs) == 0 && len(argv) > 0 && argv[0] == "head" && sourceSearchFilter(argv) {
			if source, valid := sourcePatternCall(script, binary.X); valid && source[0] == "cat" &&
				(strings.HasPrefix(left, "Read ") || strings.HasPrefix(left, "Skill ")) {
				return left, true
			}
		}
		if binary.Op == syntax.OrStmt && strings.HasPrefix(left, "Inspect ") &&
			len(argv) == 1 && argv[0] == "true" {
			label = "Inspect"
		}
		if label != "" && len(statement.Redirs) == 0 {
			return label + " " + SourceCode(script[int(statement.Pos().Offset()):int(statement.End().Offset())]), true
		}
		return "", false
	}
	if projection, _ := shellStatementProjection(statement, false); projection.Via != "" {
		return projection.display()
	}
	call, ok := statement.Cmd.(*syntax.CallExpr)
	if !ok || len(call.Args) == 0 || len(call.Assigns) != 0 {
		return "", false
	}
	command, _ := shellsyntax.Literal(call.Args[0])
	command = shellsyntax.CommandName(command)
	if len(statement.Redirs) != 0 {
		// Only discarded stderr is transparent to these search and listing previews.
		if command != "find" && command != "rg" && command != "grep" && command != "ls" {
			return "", false
		}
		for _, redirect := range statement.Redirs {
			path, literal := shellsyntax.Literal(redirect.Word)
			if redirect.Op != syntax.RdrOut || redirect.N == nil || redirect.N.Value != "2" || !literal || path != "/dev/null" {
				return "", false
			}
		}
	}
	display, ok := sourceReadCommand(script, call, cwd)
	return display, ok
}

// Remove supported timeout prefixes from the preview, preserving the remaining
// source bytes, including quoting, redirections, and pipeline operators.
func sourceTimeoutSource(script string, statement *syntax.Stmt) string {
	type span struct{ start, end int }
	var spans []span
	heredoc := false
	syntax.Walk(statement, func(node syntax.Node) bool {
		switch node.(type) {
		case *syntax.CallExpr, *syntax.FuncDecl:
			return false
		}
		if redirect, ok := node.(*syntax.Redirect); ok && redirect.Hdoc != nil {
			heredoc = true
		}
		if stmt, ok := node.(*syntax.Stmt); ok {
			if inner := shellsyntax.UnwrapTimeout(stmt); inner != stmt {
				spans = append(spans, span{int(stmt.Cmd.(*syntax.CallExpr).Args[0].Pos().Offset()), int(inner.Cmd.(*syntax.CallExpr).Args[0].Pos().Offset())})
			}
		}
		return true
	})
	source := sourceStatementSource(script, statement)
	if heredoc {
		return source
	}
	start := int(statement.Pos().Offset())
	for _, span := range slices.Backward(spans) {
		source = source[:span.start-start] + source[span.end-start:]
	}
	return source
}

func sourceTimeouts(statement *syntax.Stmt) []string {
	if inner := shellsyntax.UnwrapEnv(statement); inner != statement {
		return sourceTimeouts(inner)
	}
	unwrapped := shellsyntax.UnwrapTimeout(statement)
	if unwrapped == statement {
		return nil
	}
	args := statement.Cmd.(*syntax.CallExpr).Args
	inner := unwrapped.Cmd.(*syntax.CallExpr).Args
	var timeouts []string
	for i := 1; i < len(args)-len(inner); i += 2 {
		value, _ := shellsyntax.Literal(args[i])
		timeouts = append(timeouts, value)
	}
	return append(timeouts, sourceTimeouts(unwrapped)...)
}

// A single-file cat or nl -ba preserves source line positions through a bounded
// sed print. Multiple inputs, other numbering modes, and arbitrary sed programs
// cannot be represented as the same source ranges.
func sourcePipedRead(script string, statement *syntax.Stmt, binary *syntax.BinaryCmd, cwd string) (string, bool) {
	if binary.Op != syntax.Pipe || len(statement.Redirs) != 0 {
		return "", false
	}
	left, leftOK := sourcePatternCall(script, binary.X)
	right, rightOK := sourcePatternCall("", binary.Y)
	if !leftOK || !rightOK || len(right) != 3 ||
		right[0] != "sed" || right[1] != "-n" {
		return "", false
	}
	path := ""
	switch {
	case len(left) == 3 && left[0] == "nl" && left[1] == "-ba":
		path = left[2]
	case len(left) == 2 && left[0] == "cat":
		path = left[1]
	}
	if path == "" || strings.HasPrefix(path, "-") {
		return "", false
	}
	spans, ok := sourcePrintSpans(right[2])
	if !ok {
		return "", false
	}
	return "Read " + SourceCode(pathdisplay.ForWorkspace(cwd, path)+" "+strings.Join(spans, " ")), true
}

// Pipeline checks use the same display wrappers as individual operations.
func sourcePatternCall(script string, statement *syntax.Stmt) ([]string, bool) {
	for {
		inner := shellsyntax.UnwrapMRun(shellsyntax.UnwrapEnv(shellsyntax.UnwrapTimeout(statement)))
		if inner == statement {
			return shellsyntax.PatternCall(script, statement)
		}
		statement = inner
	}
}

func sourcePrintSpans(program string) ([]string, bool) {
	commands := strings.Split(program, ";")
	spans := make([]string, 0, len(commands))
	for _, command := range commands {
		addresses, printOnly := strings.CutSuffix(command, "p")
		start, end, hasRange := strings.Cut(addresses, ",")
		if !printOnly || !hasRange || strings.Trim(start, "0123456789") != "" ||
			strings.Trim(end, "0123456789") != "" {
			return nil, false
		}
		first, firstErr := strconv.Atoi(start)
		last, lastErr := strconv.Atoi(end)
		if firstErr != nil || lastErr != nil || first < 1 || last < first {
			return nil, false
		}
		spans = append(spans, start+":"+end)
	}
	return spans, len(spans) != 0
}

// Omit output-only pipeline helpers from the operation label. File operands,
// output-file flags, and dynamic bounds are not transparent output filters.
func sourceSearchFilter(argv []string) bool {
	if len(argv) == 0 {
		return false
	}
	switch argv[0] {
	case "head", "tail":
		if len(argv) == 1 {
			return true
		}
		bound := ""
		if len(argv) == 3 && argv[1] == "-n" {
			bound = argv[2]
		} else if len(argv) == 2 {
			var option bool
			bound, option = strings.CutPrefix(argv[1], "-")
			if !option {
				return false
			}
		}
		_, valid := sourcePositiveDecimal(bound, 1<<53-1)
		return valid
	case "sort":
		for _, arg := range argv[1:] {
			flags, ok := strings.CutPrefix(arg, "-")
			if !ok || flags == "" || strings.Trim(flags, "nru") != "" {
				return false
			}
		}
		return true
	}
	return false
}

func hasShellSetup(program *syntax.File) bool {
	setup := false
	syntax.Walk(program, func(node syntax.Node) bool {
		if setup {
			return false
		}
		switch node := node.(type) {
		case *syntax.Subshell, *syntax.CmdSubst, *syntax.ProcSubst:
			return false
		case *syntax.BinaryCmd:
			if node.Op == syntax.Pipe || node.Op == syntax.PipeAll {
				return false
			}
		case *syntax.DeclClause, *syntax.FuncDecl:
			setup = true
		case *syntax.CallExpr:
			if len(node.Args) == 0 {
				setup = len(node.Assigns) > 0
				break
			}
			args := node.Args
			if args[0].Lit() == "builtin" || args[0].Lit() == "command" {
				args = args[1:]
			}
			if len(args) > 0 {
				switch args[0].Lit() {
				case "export", "readonly", "declare", "typeset", "local", "set", "shopt",
					"trap", "source", ".", "unset", "alias", "unalias", "umask":
					setup = true
				}
			}
		}
		return !setup
	})
	return setup
}
