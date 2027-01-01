use std::path::Path;
use std::path::PathBuf;

use tree_sitter::Node;
use tree_sitter::Parser;
use tree_sitter::Tree;
use tree_sitter_bash::LANGUAGE as BASH;

use crate::shell_detect::ShellType;
use crate::shell_detect::detect_shell_type;

/// Parse the provided bash source using tree-sitter-bash, returning a Tree on
/// success or None if parsing failed.
pub fn try_parse_shell(shell_lc_arg: &str) -> Option<Tree> {
    let lang = BASH.into();
    let mut parser = Parser::new();
    #[expect(clippy::expect_used)]
    parser.set_language(&lang).expect("load bash grammar");
    let old_tree: Option<&Tree> = None;
    parser.parse(shell_lc_arg, old_tree)
}

/// Parse a script which may contain multiple simple commands joined only by
/// the safe logical/pipe/sequencing operators: `&&`, `||`, `;`, `|`.
///
/// Returns `Some(Vec<command_words>)` if every command is a plain word‑only
/// command and the parse tree does not contain disallowed constructs
/// (parentheses, redirections, substitutions, control flow, etc.). Otherwise
/// returns `None`.
pub fn try_parse_word_only_commands_sequence(tree: &Tree, src: &str) -> Option<Vec<Vec<String>>> {
    if tree.root_node().has_error() {
        return None;
    }

    // List of allowed (named) node kinds for a "word only commands sequence".
    // If we encounter a named node that is not in this list we reject.
    const ALLOWED_KINDS: &[&str] = &[
        // top level containers
        "program",
        "list",
        "pipeline",
        // commands & words
        "command",
        "command_name",
        "word",
        "string",
        "string_content",
        "raw_string",
        "number",
        "concatenation",
    ];
    // Allow only safe punctuation / operator tokens; anything else causes reject.
    const ALLOWED_PUNCT_TOKENS: &[&str] = &["&&", ";", "\"", "'"];

    let root = tree.root_node();
    let mut cursor = root.walk();
    let mut stack = vec![root];
    let mut command_nodes = Vec::new();
    while let Some(node) = stack.pop() {
        let kind = node.kind();
        if node.is_named() {
            if !ALLOWED_KINDS.contains(&kind) {
                return None;
            }
            if matches!(kind, "word" | "number") && !is_literal_word_or_number(node, src) {
                return None;
            }
            if kind == "command" {
                command_nodes.push(node);
            }
        } else if !(ALLOWED_PUNCT_TOKENS.contains(&kind)
            || kind.trim().is_empty()
            || matches!(kind, "||" | "|"))
        {
            return None;
        }
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    // Walk uses a stack (LIFO), so re-sort by position to restore source order.
    command_nodes.sort_by_key(Node::start_byte);

    let mut commands = Vec::new();
    for node in command_nodes {
        commands.push(parse_plain_command_from_node(node, src)?);
    }
    Some(commands)
}

/// Parses a shell script consisting only of plain commands joined by safe operators.
pub fn parse_shell_script_into_commands(script: &str) -> Option<Vec<Vec<String>>> {
    let tree = try_parse_shell(script)?;
    try_parse_word_only_commands_sequence(&tree, script)
}

/// Source words of one simple command for display classification, allowing
/// home-relative paths, named variables in mcat operands, glob/brace patterns,
/// and stderr-only redirections
/// (`2>/dev/null`, `2>&1`). These are not runtime arguments and must not be
/// used for approval decisions.
pub fn display_command_words(
    script: &str,
    accepts_variable_paths: fn(&[String]) -> bool,
) -> Option<Vec<String>> {
    command_words_with_parser(script, |words, node, src| {
        parse_display_shell_word(node, src, || accepts_variable_paths(words))
    })
}

/// Extracts literal command words for a single simple command, rejecting globs,
/// brace expansions, and variable/command substitutions.
pub fn literal_command_words(script: &str) -> Option<Vec<String>> {
    command_words_with_parser(script, |_, node, src| parse_literal_shell_word(node, src))
}

/// Extracts the leftmost literal command name from a shell snippet, even when
/// its arguments contain expansions or redirections.
pub fn leading_command_name(script: &str) -> Option<String> {
    let tree = try_parse_shell(script)?;
    let mut node = tree.root_node();
    if node.has_error() {
        return None;
    }
    loop {
        match node.kind() {
            "program" | "list" | "pipeline" | "redirected_statement" => {
                node = node.named_child(0)?;
            }
            "command" => {
                let name = node.child_by_field_name("name")?;
                return parse_literal_shell_word(name.named_child(0)?, script);
            }
            _ => return None,
        }
    }
}

fn command_words_with_parser(
    script: &str,
    parse_arg: impl Fn(&[String], Node<'_>, &str) -> Option<String>,
) -> Option<Vec<String>> {
    let tree = try_parse_shell(script)?;
    let root = tree.root_node();
    if root.has_error() || root.named_child_count() != 1 {
        return None;
    }
    let top = root.named_child(0)?;
    let command = match top.kind() {
        "command" => top,
        "redirected_statement" => {
            let mut cursor = top.walk();
            let mut inner = None;
            for child in top.named_children(&mut cursor) {
                match child.kind() {
                    "command" if inner.is_none() => inner = Some(child),
                    "file_redirect" if is_harmless_stderr_redirect(child, script) => {}
                    _ => return None,
                }
            }
            inner?
        }
        _ => return None,
    };
    let mut words = Vec::new();
    let mut found_command_name = false;
    let mut cursor = command.walk();
    for child in command.named_children(&mut cursor) {
        if child.kind() == "command_name" {
            let command_name = parse_literal_shell_word(child.named_child(0)?, script)?;
            words.push(command_name);
            found_command_name = true;
        } else if found_command_name {
            words.push(parse_arg(&words, child, script)?);
        } else {
            return None;
        }
    }
    found_command_name.then_some(words)
}

fn is_harmless_stderr_redirect(node: Node<'_>, src: &str) -> bool {
    let Ok(text) = node.utf8_text(src.as_bytes()) else {
        return false;
    };
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    matches!(
        compact.as_str(),
        "2>/dev/null" | "2>'/dev/null'" | "2>\"/dev/null\"" | "2>&1"
    )
}

// Keep plain variable references as authored. Parameter operators, array
// subscripts and command substitutions can have effects even in double quotes.
fn is_named_variable(node: Node<'_>, src: &str) -> bool {
    if !matches!(node.kind(), "simple_expansion" | "expansion") {
        return false;
    }
    let Some(name) = node.named_child(0) else {
        return false;
    };
    let text = &src[node.byte_range()];
    let variable = &src[name.byte_range()];
    name.kind() == "variable_name"
        && (text.strip_prefix('$') == Some(variable)
            || text.strip_prefix("${").and_then(|s| s.strip_suffix('}')) == Some(variable))
}

fn parse_display_shell_word(
    node: Node<'_>,
    src: &str,
    accepts_variable_paths: impl Fn() -> bool + Copy,
) -> Option<String> {
    match node.kind() {
        "word" | "number" => is_display_word_or_number(node, src)
            .then(|| node.utf8_text(src.as_bytes()).ok().map(str::to_owned))
            .flatten(),
        "brace_expression" => {
            let text = node.utf8_text(src.as_bytes()).ok()?;
            (!text.contains(['$', '`', '\\', '\n'])).then(|| text.to_owned())
        }
        "simple_expansion" | "expansion"
            if accepts_variable_paths() && is_named_variable(node, src) =>
        {
            Some(src[node.byte_range()].to_owned())
        }
        "string" if accepts_variable_paths() => {
            let mut cursor = node.walk();
            if node
                .named_children(&mut cursor)
                .all(|part| part.kind() == "string_content" || is_named_variable(part, src))
                && !src[node.byte_range()].contains('\\')
            {
                Some(src[node.start_byte() + 1..node.end_byte() - 1].to_owned())
            } else {
                parse_double_quoted_string(node, src)
            }
        }
        "string" => parse_double_quoted_string(node, src),
        "raw_string" => parse_raw_string(node, src),
        "concatenation" => {
            let mut concatenated = String::new();
            let mut cursor = node.walk();
            for part in node.named_children(&mut cursor) {
                concatenated.push_str(&parse_display_shell_word(
                    part,
                    src,
                    accepts_variable_paths,
                )?);
            }
            (!concatenated.is_empty()).then_some(concatenated)
        }
        _ => None,
    }
}

fn is_display_word_or_number(node: Node<'_>, src: &str) -> bool {
    if !matches!(node.kind(), "word" | "number") || node.named_child_count() != 0 {
        return false;
    }
    node.utf8_text(src.as_bytes()).is_ok_and(|word| {
        !word.starts_with('=') && !word.contains(['$', '`', '\\', '#', '^', '\n'])
    })
}

pub fn extract_bash_command(command: &[String]) -> Option<(&str, &str)> {
    let [shell, flag, script] = command else {
        return None;
    };
    if !matches!(flag.as_str(), "-lc" | "-c")
        || !matches!(
            detect_shell_type(PathBuf::from(shell)),
            Some(ShellType::Zsh) | Some(ShellType::Bash) | Some(ShellType::Sh)
        )
    {
        return None;
    }
    Some((shell, script))
}

/// Authored top-level steps and an optional literal leading `cd` operand.
/// Pipelines and compound statements remain intact. No command is evaluated.
pub fn display_steps(script: &str) -> Option<(Vec<&str>, Option<String>)> {
    let tree = try_parse_shell(script)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut pending = vec![root];
    let mut steps = Vec::new();
    let mut has_or = false;
    while let Some(node) = pending.pop() {
        if matches!(node.kind(), "program" | "list") {
            for index in (0..node.child_count()).rev() {
                let child = node.child(index)?;
                match child.kind() {
                    "&&" | ";" | "\n" | "comment" => {}
                    "||" => has_or = true,
                    "&" => return None,
                    _ if child.is_named() => pending.push(child),
                    _ => return None,
                }
            }
        } else {
            steps.push(node);
        }
    }
    if steps.len() < 2 {
        return None;
    }
    let first = steps[0];
    let directory = if !has_or
        && first.kind() == "command"
        && first
            .child_by_field_name("name")?
            .utf8_text(script.as_bytes())
            .ok()?
            == "cd"
    {
        let mut cursor = first.walk();
        let words = first
            .named_children(&mut cursor)
            .skip(1)
            .map(|word| parse_literal_shell_word(word, script))
            .collect::<Option<Vec<_>>>();
        match words.as_deref() {
            Some([dir]) if !dir.is_empty() && !dir.starts_with(['-', '~']) => Some(dir.clone()),
            Some([sep, dir]) if sep == "--" && !dir.is_empty() && dir != "-" => Some(dir.clone()),
            _ => None,
        }
    } else {
        None
    };
    // A later directory change, including a shell builtin invocation, makes a
    // shared effective directory misleading. Keep the authored cd step.
    let directory = directory.filter(|_| {
        !steps[1..].iter().any(|step| {
            let mut nodes = vec![*step];
            while let Some(node) = nodes.pop() {
                if node.kind() == "command" {
                    let name = node
                        .child_by_field_name("name")
                        .and_then(|name| name.named_child(0))
                        .and_then(|name| parse_literal_shell_word(name, script));
                    if matches!(
                        name.as_deref(),
                        None | Some(
                            "cd" | "pushd"
                                | "popd"
                                | "builtin"
                                | "command"
                                | "."
                                | "source"
                                | "eval"
                        )
                    ) {
                        return true;
                    }
                }
                nodes.extend(node.named_children(&mut node.walk()));
            }
            false
        })
    });
    let sources = steps
        .iter()
        .map(|node| node.utf8_text(script.as_bytes()).ok())
        .collect::<Option<Vec<_>>>()?;
    Some((sources, directory))
}

/// Returns the sequence of plain commands within a `bash -lc "..."` or
/// `zsh -lc "..."` invocation when the script only contains word-only commands
/// joined by safe operators.
pub fn parse_shell_lc_plain_commands(command: &[String]) -> Option<Vec<Vec<String>>> {
    let (_, script) = extract_bash_command(command)?;
    parse_shell_script_into_commands(script)
}

/// Extracts the literal portions of command invocations from a shell script.
///
/// Unlike [`parse_shell_lc_plain_commands`], this accepts complex shell syntax
/// and returns the statically known words from every command node in a valid
/// syntax tree. Dynamic words and redirections are omitted. This is suitable
/// for identifying dangerous literal commands, but must not be used to prove
/// that a command is safe.
pub(crate) fn parse_shell_lc_literal_commands(command: &[String]) -> Option<Vec<Vec<String>>> {
    let (_, script) = extract_bash_command(command)?;
    let tree = try_parse_shell(script)?;
    Some(
        command_nodes(&tree)?
            .into_iter()
            .filter_map(|node| parse_literal_command_from_node(node, script))
            .collect(),
    )
}

/// Candidate Git arguments across compound commands and recognized wrappers.
/// Never skip dynamic arguments: omitting a value in `git -C "$dir" commit`
/// would hide the commit. A known rebase needs no operands for HEAD checks.
pub fn git_command_hints(script: &str) -> Vec<Vec<String>> {
    if !script.contains("git") {
        return Vec::new();
    }
    let Some(tree) = try_parse_shell(script) else {
        return Vec::new();
    };
    let mut hints = Vec::new();
    for node in command_nodes(&tree).unwrap_or_default() {
        if let Some(words) = parse_plain_command_from_node(node, script) {
            if let Some(args) = git_args(&words) {
                hints.push(args.to_vec());
            }
        } else if is_rebase_command(node, script) {
            hints.push(vec!["rebase".to_owned()]);
        } else {
            return Vec::new();
        }
    }
    hints
}

fn git_args(words: &[String]) -> Option<&[String]> {
    let words = unwrap_exec_wrappers(words)?;
    let words = match words {
        [wrapper, rest @ ..] if Path::new(wrapper).ends_with("rtk") => rest,
        _ => words,
    };
    let (exe, args) = words.split_first()?;
    Path::new(exe).ends_with("git").then_some(args)
}

fn is_rebase_command(cmd: Node<'_>, src: &str) -> bool {
    // GIT_EDITOR=... is not argv. Quoted scalar variables occupy one
    // argument (e.g. -C "$repo"); stop at any uncertain word boundary.
    let mut cursor = cmd.walk();
    let prefix: Vec<_> = cmd
        .named_children(&mut cursor)
        .skip_while(|node| node.kind() == "variable_assignment")
        .map_while(|node| {
            if node.kind() == "command_name" {
                return parse_literal_shell_word(node.named_child(0)?, src);
            }
            parse_display_shell_word(node, src, || node.kind() == "string")
        })
        .collect();
    git_args(&prefix)
        .and_then(|args| crate::git_argv::scan_git_invocation(args, &[]))
        .is_some_and(|inv| inv.command == "rebase")
}

fn command_nodes(tree: &Tree) -> Option<Vec<Node<'_>>> {
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }

    let mut commands = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "command" {
            commands.push(node);
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            stack.push(child);
        }
    }

    Some(commands)
}

fn parse_plain_command_from_node(cmd: tree_sitter::Node, src: &str) -> Option<Vec<String>> {
    if cmd.kind() != "command" {
        return None;
    }
    let mut words = Vec::new();
    let mut cursor = cmd.walk();
    for child in cmd.named_children(&mut cursor) {
        match child.kind() {
            "command_name" => {
                let word_node = child.named_child(0)?;
                if word_node.kind() != "word" {
                    return None;
                }
                words.push(word_node.utf8_text(src.as_bytes()).ok()?.to_owned());
            }
            "word" | "number" => {
                words.push(child.utf8_text(src.as_bytes()).ok()?.to_owned());
            }
            "string" => {
                let parsed = parse_double_quoted_string(child, src)?;
                words.push(parsed);
            }
            "raw_string" => {
                let parsed = parse_raw_string(child, src)?;
                words.push(parsed);
            }
            "concatenation" => {
                // Handle concatenated arguments like -g"*.py"
                let mut concatenated = String::new();
                let mut concat_cursor = child.walk();
                for part in child.named_children(&mut concat_cursor) {
                    match part.kind() {
                        "word" | "number" => {
                            concatenated
                                .push_str(part.utf8_text(src.as_bytes()).ok()?.to_owned().as_str());
                        }
                        "string" => {
                            let parsed = parse_double_quoted_string(part, src)?;
                            concatenated.push_str(&parsed);
                        }
                        "raw_string" => {
                            let parsed = parse_raw_string(part, src)?;
                            concatenated.push_str(&parsed);
                        }
                        _ => return None,
                    }
                }
                if concatenated.is_empty() {
                    return None;
                }
                words.push(concatenated);
            }
            _ => return None,
        }
    }
    Some(words)
}

fn parse_literal_command_from_node(cmd: Node<'_>, src: &str) -> Option<Vec<String>> {
    if cmd.kind() != "command" {
        return None;
    }

    let mut words = Vec::new();
    let mut found_command_name = false;
    let mut cursor = cmd.walk();
    for child in cmd.named_children(&mut cursor) {
        if child.kind() == "command_name" {
            let command_name = parse_literal_shell_word(child.named_child(0)?, src)?;
            words.push(command_name);
            found_command_name = true;
        } else if found_command_name && let Some(word) = parse_literal_shell_word(child, src) {
            words.push(word);
        }
    }

    found_command_name.then_some(words)
}

fn parse_literal_shell_word(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "word" | "number" if is_literal_word_or_number(node, src) => {
            Some(node.utf8_text(src.as_bytes()).ok()?.to_owned())
        }
        "string" => parse_double_quoted_string(node, src),
        "raw_string" => parse_raw_string(node, src),
        "concatenation" => {
            let mut concatenated = String::new();
            let mut cursor = node.walk();
            for part in node.named_children(&mut cursor) {
                concatenated.push_str(&parse_literal_shell_word(part, src)?);
            }
            (!concatenated.is_empty()).then_some(concatenated)
        }
        _ => None,
    }
}

const SHELL_WORD_METACHARACTERS: &[char] =
    &['{', '}', '*', '?', '[', ']', '\\', '~', '^', '#', '$', '`'];

fn is_literal_word_or_number(node: Node<'_>, src: &str) -> bool {
    if !matches!(node.kind(), "word" | "number") {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor).next().is_none()
        && node.utf8_text(src.as_bytes()).is_ok_and(|word| {
            // A tree-sitter word can still undergo shell expansion or escape
            // removal. Do not use its source spelling as proof of runtime argv.
            // Include Zsh's equals expansion and extended glob syntax because
            // this parser is also used for Zsh commands.
            !word.starts_with('=') && !word.contains(SHELL_WORD_METACHARACTERS)
        })
}

fn parse_double_quoted_string(node: Node, src: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }

    let mut cursor = node.walk();
    for part in node.named_children(&mut cursor) {
        if part.kind() != "string_content" {
            return None;
        }
    }
    let raw = node.utf8_text(src.as_bytes()).ok()?;
    let stripped = raw
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))?;
    // Double quotes suppress globbing and brace expansion, but not escape
    // removal. Only accept contents whose source spelling is already literal.
    if stripped
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'\\' && matches!(pair[1], b'$' | b'`' | b'"' | b'\\' | b'\n'))
    {
        return None;
    }
    Some(stripped.to_owned())
}

fn parse_raw_string(node: Node, src: &str) -> Option<String> {
    if node.kind() != "raw_string" {
        return None;
    }

    let raw_string = node.utf8_text(src.as_bytes()).ok()?;
    let stripped = raw_string
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''));
    stripped.map(str::to_owned)
}

fn unwrap_command_node<'a>(mut node: Node<'a>) -> Option<Node<'a>> {
    loop {
        match node.kind() {
            "command" => return Some(node),
            "redirected_statement" => {
                let mut cursor = node.walk();
                node = node
                    .named_children(&mut cursor)
                    .find(|child| child.kind() == "command")?;
            }
            _ => return None,
        }
    }
}

fn statement_enables_pipefail(stmt: Node<'_>, src: &str) -> bool {
    let Some(cmd) = unwrap_command_node(stmt) else {
        return false;
    };
    let Some(words) = parse_literal_command_from_node(cmd, src) else {
        return false;
    };
    if words.first().map(String::as_str) != Some("set") {
        return false;
    }
    let mut idx = 1;
    while idx < words.len() {
        let arg = words[idx].as_str();
        if (arg == "-o" || (arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with('o')))
            && words.get(idx + 1).map(String::as_str) == Some("pipefail")
        {
            return true;
        }
        idx += 1;
    }
    false
}

fn unwrap_exec_wrappers(mut words: &[String]) -> Option<&[String]> {
    loop {
        let (first, rest) = words.split_first()?;
        let base = Path::new(first).file_name()?.to_str()?;
        match base {
            "timeout" => {
                let mut idx = 0;
                while idx < rest.len() {
                    let arg = rest[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-k" | "--kill-after" | "-s" | "--signal") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                // Skip duration operand.
                idx += 1;
                if idx >= rest.len() {
                    return None;
                }
                words = &rest[idx..];
            }
            "env" => {
                let mut idx = 0;
                while idx < rest.len() {
                    let arg = rest[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-u" | "--unset") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    if arg.contains('=') && !arg.starts_with('=') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                if idx >= rest.len() {
                    return None;
                }
                words = &rest[idx..];
            }
            "mrun" => {
                let mut idx = 0;
                while idx < rest.len() {
                    let arg = rest[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-n" | "--max-lines" | "--max-tokens" | "-t") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                if idx >= rest.len() {
                    return None;
                }
                words = &rest[idx..];
            }
            "command" => {
                let mut idx = 0;
                while idx < rest.len() {
                    let arg = rest[idx].as_str();
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-v" | "-V") {
                        return None;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
                if idx >= rest.len() {
                    return None;
                }
                words = &rest[idx..];
            }
            _ => return Some(words),
        }
    }
}

/// Reports whether exit code 1 from a search script means "no matches"
/// (grep/rg family or git grep as the final command, excluding pipelines
/// under set -o pipefail).
pub fn search_exit_one_is_no_match(script: &str) -> bool {
    let Some(tree) = try_parse_shell(script) else {
        return false;
    };
    let root = tree.root_node();
    if root.has_error() {
        return false;
    }
    let mut cursor = root.walk();
    let stmts: Vec<Node<'_>> = root
        .named_children(&mut cursor)
        .filter(|child| child.kind() != "comment")
        .collect();
    let Some(&last) = stmts.last() else {
        return false;
    };
    let target = if last.kind() == "pipeline" {
        if stmts[..stmts.len() - 1]
            .iter()
            .any(|prev| statement_enables_pipefail(*prev, script))
        {
            return false;
        }
        let mut pcursor = last.walk();
        let Some(final_stage) = last.named_children(&mut pcursor).last() else {
            return false;
        };
        final_stage
    } else {
        last
    };
    let Some(cmd) = unwrap_command_node(target) else {
        return false;
    };
    let Some(words) = parse_literal_command_from_node(cmd, script) else {
        return false;
    };
    let Some(words) = unwrap_exec_wrappers(&words) else {
        return false;
    };
    let Some((first, rest)) = words.split_first() else {
        return false;
    };
    let Some(base) = Path::new(first).file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    match base {
        "rg" | "grep" | "egrep" | "fgrep" | "ag" | "ack" | "pt" | "rga" => true,
        "git" => {
            let mut idx = 0;
            while idx < rest.len() {
                let arg = rest[idx].as_str();
                if matches!(arg, "-C" | "-c" | "--git-dir" | "--work-tree") {
                    idx += 2;
                    continue;
                }
                if arg == "grep" {
                    return true;
                }
                if arg.starts_with('-') {
                    idx += 1;
                    continue;
                }
                return false;
            }
            false
        }
        _ => false,
    }
}

fn collect_and_chain<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) -> bool {
    if node.kind() != "list" {
        out.push(node);
        return true;
    }
    let mut left = None;
    let mut right = None;
    let mut is_and = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "&&" {
            is_and = true;
        } else if child.is_named() {
            if left.is_none() {
                left = Some(child);
            } else if right.is_none() {
                right = Some(child);
            } else {
                return false;
            }
        } else if !child.kind().trim().is_empty() {
            return false;
        }
    }
    if !is_and {
        return false;
    }
    let (Some(l), Some(r)) = (left, right) else {
        return false;
    };
    collect_and_chain(l, out) && collect_and_chain(r, out)
}

fn skill_read_returns_to_shell(node: Node<'_>, src: &str) -> bool {
    let mut chain = Vec::new();
    if !collect_and_chain(node, &mut chain) {
        return false;
    }
    chain.into_iter().all(|step| {
        let Some(cmd) = unwrap_command_node(step) else {
            return false;
        };
        let Some(words) = parse_literal_command_from_node(cmd, src) else {
            return false;
        };
        let Some(first) = words.first() else {
            return false;
        };
        matches!(
            first.as_str(),
            "cat"
                | "cd"
                | "false"
                | "find"
                | "git"
                | "grep"
                | "ls"
                | "mcat"
                | "pwd"
                | "rg"
                | "sed"
                | "skills-mgr"
                | "true"
        )
    })
}

fn skill_name_from_path(arg: &str) -> Option<String> {
    let path = Path::new(arg);
    if path.file_name()?.to_str()? != "SKILL.md" {
        return None;
    }
    let parent = path.parent()?;
    let name = parent.file_name()?.to_str()?;
    (!name.is_empty() && name != ".").then(|| name.to_owned())
}

fn is_mcat_range_token(token: &str) -> bool {
    let Some((start, end)) = token.split_once(':') else {
        return false;
    };
    !start.is_empty()
        && !end.is_empty()
        && start.bytes().all(|b| b.is_ascii_digit())
        && end.bytes().all(|b| b.is_ascii_digit())
}

fn push_unique(out: &mut Vec<String>, name: String) {
    if !name.is_empty() && !out.contains(&name) {
        out.push(name);
    }
}

fn extract_skill_reads_from_argv(argv: &[String], out: &mut Vec<String>) {
    if let Some((_, inner)) = extract_bash_command(argv) {
        for name in confirmed_skill_reads(inner) {
            push_unique(out, name);
        }
        return;
    }
    let Some((first, args)) = argv.split_first() else {
        return;
    };
    match first.as_str() {
        "skills-mgr" => {
            if args.first().map(String::as_str) == Some("get")
                && let Some(target) = args.get(1)
            {
                let name = target.split('/').next().unwrap_or("");
                if !name.is_empty() && !name.starts_with('-') {
                    push_unique(out, name.to_owned());
                }
            }
        }
        "cat" => {
            for arg in args {
                if !arg.starts_with('-')
                    && let Some(name) = skill_name_from_path(arg)
                {
                    push_unique(out, name);
                }
            }
        }
        "mcat" => {
            let mut idx = 0;
            let mut options = true;
            while idx < args.len() {
                let arg = args[idx].as_str();
                if options && arg == "--" {
                    options = false;
                    idx += 1;
                    continue;
                }
                if options && matches!(arg, "-n" | "--max-tokens") {
                    idx += 2;
                    continue;
                }
                if options && arg.starts_with('-') {
                    idx += 1;
                    continue;
                }
                if !is_mcat_range_token(arg)
                    && let Some(name) = skill_name_from_path(arg)
                {
                    push_unique(out, name);
                }
                idx += 1;
            }
        }
        _ => {}
    }
}

/// Identifies skill names confirmed as read when a shell script exits with status 0.
///
/// A successful && chain confirms all of its steps. A plain semicolon / newline
/// sequence only confirms its last statement. Earlier calls must return to the shell.
pub fn confirmed_skill_reads(script: &str) -> Vec<String> {
    let Some(tree) = try_parse_shell(script) else {
        return Vec::new();
    };
    let root = tree.root_node();
    if root.has_error() {
        return Vec::new();
    }
    let mut cursor = root.walk();
    let stmts: Vec<Node<'_>> = root
        .named_children(&mut cursor)
        .filter(|child| child.kind() != "comment")
        .collect();
    let Some(&last) = stmts.last() else {
        return Vec::new();
    };
    for &earlier in &stmts[..stmts.len() - 1] {
        if !skill_read_returns_to_shell(earlier, script) {
            return Vec::new();
        }
    }
    let mut chain = Vec::new();
    if !collect_and_chain(last, &mut chain) || chain.is_empty() {
        return Vec::new();
    }
    for &earlier in &chain[..chain.len() - 1] {
        if !skill_read_returns_to_shell(earlier, script) {
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    for step in chain {
        if let Some(cmd) = unwrap_command_node(step)
            && let Some(words) = parse_literal_command_from_node(cmd, script)
        {
            extract_skill_reads_from_argv(&words, &mut out);
        }
    }
    out
}

/// Identifies skill names confirmed as read for a direct argv invocation.
pub fn confirmed_skill_reads_from_argv(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    extract_skill_reads_from_argv(argv, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn parse_seq(src: &str) -> Option<Vec<Vec<String>>> {
        parse_shell_script_into_commands(src)
    }

    #[test]
    fn rebase_hints_need_a_known_subcommand_but_not_literal_revisions() {
        for script in [
            r#"GIT_EDITOR=true git rebase --continue"#,
            r#"git -C "$repo" rebase --onto main "$old""#,
            "rtk git rebase $base",
        ] {
            assert_eq!(git_command_hints(script), [vec!["rebase"]], "{script}");
        }
        for script in [
            "git -C $repo rebase main",
            r#"git "$action" rebase main"#,
            r#"git rebase "$base" && git "$action" -am edit"#,
            "echo git rebase main",
        ] {
            assert!(git_command_hints(script).is_empty(), "{script}");
        }
    }

    #[test]
    fn git_hints_do_not_shift_expanded_arguments_into_command_positions() {
        for script in [
            r#"git reset --soft HEAD && git -C "$dir" commit -am edit"#,
            r#"git checkout main; git "$action" -am edit"#,
        ] {
            assert!(git_command_hints(script).is_empty(), "{script}");
        }
        assert_eq!(
            git_command_hints("git -C repo rebase main && printf edit > file"),
            [vec!["-C", "repo", "rebase", "main"]]
        );
    }

    #[test]
    fn accepts_single_simple_command() {
        let cmds = parse_seq("ls -1").unwrap();
        assert_eq!(cmds, vec![vec!["ls".to_string(), "-1".to_string()]]);
    }

    #[test]
    fn accepts_multiple_commands_with_allowed_operators() {
        let src = "ls && pwd; echo 'hi there' | wc -l";
        let cmds = parse_seq(src).unwrap();
        let expected: Vec<Vec<String>> = vec![
            vec!["ls".to_string()],
            vec!["pwd".to_string()],
            vec!["echo".to_string(), "hi there".to_string()],
            vec!["wc".to_string(), "-l".to_string()],
        ];
        assert_eq!(cmds, expected);
    }

    #[test]
    fn extracts_double_and_single_quoted_strings() {
        let cmds = parse_seq("echo \"hello world\"").unwrap();
        assert_eq!(
            cmds,
            vec![vec!["echo".to_string(), "hello world".to_string()]]
        );

        let cmds2 = parse_seq("echo 'hi there'").unwrap();
        assert_eq!(
            cmds2,
            vec![vec!["echo".to_string(), "hi there".to_string()]]
        );
    }

    #[test]
    fn accepts_double_quoted_strings_with_newlines() {
        let cmds = parse_seq("git commit -m \"line1\nline2\"").unwrap();
        assert_eq!(
            cmds,
            vec![vec![
                "git".to_string(),
                "commit".to_string(),
                "-m".to_string(),
                "line1\nline2".to_string(),
            ]]
        );
    }

    #[test]
    fn accepts_mixed_quote_concatenation() {
        assert_eq!(
            parse_seq(r#"echo "/usr"'/'"local"/bin"#).unwrap(),
            vec![vec!["echo".to_string(), "/usr/local/bin".to_string()]]
        );
        assert_eq!(
            parse_seq(r#"echo '/usr'"/"'local'/bin"#).unwrap(),
            vec![vec!["echo".to_string(), "/usr/local/bin".to_string()]]
        );
    }

    #[test]
    fn rejects_double_quoted_strings_with_expansions() {
        assert!(parse_seq(r#"echo "hi ${USER}""#).is_none());
        assert!(parse_seq(r#"echo "$HOME""#).is_none());
    }

    #[test]
    fn accepts_numbers_as_words() {
        let cmds = parse_seq("echo 123 456").unwrap();
        assert_eq!(
            cmds,
            vec![vec![
                "echo".to_string(),
                "123".to_string(),
                "456".to_string()
            ]]
        );
    }

    #[test]
    fn rejects_parentheses_and_subshells() {
        assert!(parse_seq("(ls)").is_none());
        assert!(parse_seq("ls || (pwd && echo hi)").is_none());
    }

    #[test]
    fn rejects_redirections_and_unsupported_operators() {
        assert!(parse_seq("ls > out.txt").is_none());
        assert!(parse_seq("echo hi & echo bye").is_none());
    }

    #[test]
    fn rejects_command_and_process_substitutions_and_expansions() {
        assert!(parse_seq("echo $(pwd)").is_none());
        assert!(parse_seq("echo `pwd`").is_none());
        assert!(parse_seq("echo $HOME").is_none());
        assert!(parse_seq("echo \"hi $USER\"").is_none());
    }

    #[test]
    fn rejects_runtime_expansion_in_plain_words() {
        for script in [
            "find . -{delete,print}",
            "rg --pre{=,=sh} pattern payload.sh",
            "find . -del*",
            "find . -delet?",
            "find . -delet[e]",
            r"find . -de\lete",
            "echo ~",
            "echo ~HOME",
            "echo HEAD~1",
            "echo HEAD^",
            "echo file~",
            "echo =sh",
            "echo foo^bar",
            "echo foo#bar",
            "l* -l",
        ] {
            for shell in ["bash", "zsh"] {
                for flag in ["-c", "-lc"] {
                    let command = [shell, flag, script].map(str::to_owned);
                    assert_eq!(parse_shell_lc_plain_commands(&command), None, "{command:?}");
                }
            }
        }
    }

    #[test]
    fn preserves_quoted_literals() {
        for (script, expected) in [
            (r#"rg -g"*.py" pattern"#, vec!["rg", "-g*.py", "pattern"]),
            (r#"echo "\n""#, vec!["echo", r"\n"]),
            (
                r#"echo "~HOME" 'HEAD~1' "HEAD^" 'foo#bar' "=sh" 'file~'"#,
                vec![
                    "echo", "~HOME", "HEAD~1", "HEAD^", "foo#bar", "=sh", "file~",
                ],
            ),
            (
                r#"echo -"{a,b}" '*?[]~^#=\\'"#,
                vec!["echo", "-{a,b}", r"*?[]~^#=\\"],
            ),
        ] {
            let expected = vec![expected.into_iter().map(str::to_owned).collect::<Vec<_>>()];
            assert_eq!(
                parse_shell_script_into_commands(script),
                Some(expected),
                "{script:?}"
            );
        }
    }

    #[test]
    fn rejects_double_quoted_escapes() {
        for script in [
            r#"echo "\$HOME\`\"\\\n""#,
            "find . \"-de\\\nlete\"",
            r#"echo "\\""#,
        ] {
            assert_eq!(parse_seq(script), None, "{script:?}");
            for shell in ["bash", "zsh"] {
                let command = [shell, "-lc", script].map(str::to_owned);
                assert_eq!(parse_shell_lc_plain_commands(&command), None, "{command:?}");
            }
        }
    }

    #[test]
    fn rejects_variable_assignment_prefix() {
        assert!(parse_seq("FOO=bar ls").is_none());
    }

    #[test]
    fn rejects_trailing_operator_parse_error() {
        assert!(parse_seq("ls &&").is_none());
    }

    #[test]
    fn rejects_empty_command_position_with_leading_operator() {
        assert!(parse_seq("&& ls").is_none());
    }

    #[test]
    fn rejects_empty_command_position_with_double_separator() {
        assert!(parse_seq("ls ;; pwd").is_none());
    }

    #[test]
    fn rejects_empty_command_position_with_empty_pipeline_segment() {
        assert!(parse_seq("ls | | wc").is_none());
    }

    #[test]
    fn parse_zsh_lc_plain_commands() {
        let command = vec!["zsh".to_string(), "-lc".to_string(), "ls".to_string()];
        let parsed = parse_shell_lc_plain_commands(&command).unwrap();
        assert_eq!(parsed, vec![vec!["ls".to_string()]]);
    }

    #[test]
    fn accepts_concatenated_flag_and_value() {
        // Test case: -g"*.py" (flag directly concatenated with quoted value)
        let cmds = parse_seq("rg -n \"foo\" -g\"*.py\"").unwrap();
        assert_eq!(
            cmds,
            vec![vec![
                "rg".to_string(),
                "-n".to_string(),
                "foo".to_string(),
                "-g*.py".to_string(),
            ]]
        );
    }

    #[test]
    fn accepts_concatenated_flag_with_single_quotes() {
        let cmds = parse_seq("grep -n 'pattern' -g'*.txt'").unwrap();
        assert_eq!(
            cmds,
            vec![vec![
                "grep".to_string(),
                "-n".to_string(),
                "pattern".to_string(),
                "-g*.txt".to_string(),
            ]]
        );
    }

    #[test]
    fn rejects_concatenation_with_variable_substitution() {
        // Environment variables in concatenated strings should be rejected
        assert!(parse_seq("rg -g\"$VAR\" pattern").is_none());
        assert!(parse_seq("rg -g\"${VAR}\" pattern").is_none());
    }

    #[test]
    fn rejects_concatenation_with_command_substitution() {
        // Command substitution in concatenated strings should be rejected
        assert!(parse_seq("rg -g\"$(pwd)\" pattern").is_none());
        assert!(parse_seq("rg -g\"$(echo '*.py')\" pattern").is_none());
    }

    #[test]
    fn display_command_words_allows_globs_and_stderr_redirects_only() {
        let display_command_words = |script: &str| display_command_words(script, |_| false);
        assert_eq!(
            display_command_words(
                "rg -n 'pattern' --glob '!*.lock' .gitignore CONTEXT* setup.sh .gemini .local 2>/dev/null"
            ),
            Some(vec![
                "rg".to_string(),
                "-n".to_string(),
                "pattern".to_string(),
                "--glob".to_string(),
                "!*.lock".to_string(),
                ".gitignore".to_string(),
                "CONTEXT*".to_string(),
                "setup.sh".to_string(),
                ".gemini".to_string(),
                ".local".to_string(),
            ])
        );
        assert_eq!(
            display_command_words("mcat .codex/{A,B}.md 2>&1"),
            Some(vec!["mcat".to_string(), ".codex/{A,B}.md".to_string()])
        );
        assert!(display_command_words("cat a.txt > b.txt").is_none());
        assert!(display_command_words("rg $VAR src").is_none());
        assert!(display_command_words("rg $(pwd) src").is_none());
    }

    #[test]
    fn search_exit_one_is_no_match_handles_wrappers_and_pipelines() {
        assert!(search_exit_one_is_no_match("rg needle AGENTS.md"));
        assert!(search_exit_one_is_no_match("./tools/rg needle AGENTS.md"));
        assert!(search_exit_one_is_no_match(
            r#""rg" nonexistent_needle AGENTS.md"#
        ));
        assert!(search_exit_one_is_no_match("rg -F 'pipefail' README.md"));
        assert!(search_exit_one_is_no_match(
            "timeout 5 env FOO=1 grep foo bar"
        ));
        assert!(search_exit_one_is_no_match("git -C repo grep foo"));
        assert!(search_exit_one_is_no_match(
            "grep -F missing AGENTS.md | grep -F also_missing"
        ));
        assert!(!search_exit_one_is_no_match(
            "find missing-dir -name '*.rs' 2>/dev/null"
        ));
        assert!(!search_exit_one_is_no_match(
            "set -o pipefail\nfind missing | grep foo"
        ));
        assert!(!search_exit_one_is_no_match("git status"));
    }

    #[test]
    fn confirmed_skill_reads_matches_chain_and_semicolon_semantics() {
        assert_eq!(
            confirmed_skill_reads("cat AGENTS.md; skills-mgr get review-pr/references/check.md"),
            vec!["review-pr".to_string()]
        );
        assert_eq!(
            confirmed_skill_reads("cat /installed/checker/SKILL.md && pwd"),
            vec!["checker".to_string()]
        );
        assert_eq!(
            confirmed_skill_reads(
                "cat /skills/alpha/SKILL.md && mcat /skills/beta/SKILL.md 1:20 && skills-mgr get alpha"
            ),
            vec!["alpha".to_string(), "beta".to_string()]
        );
        assert_eq!(
            confirmed_skill_reads("cat /skills/one/SKILL.md; cat /skills/two/SKILL.md"),
            vec!["two".to_string()]
        );
        assert!(confirmed_skill_reads("skills-mgr get masked; pwd").is_empty());
        assert!(confirmed_skill_reads("exit 0 && skills-mgr get skipped").is_empty());
        assert!(confirmed_skill_reads("skills-mgr get -flag").is_empty());
        assert!(confirmed_skill_reads("skills-mgr run only-script/example.sh").is_empty());
    }
}
