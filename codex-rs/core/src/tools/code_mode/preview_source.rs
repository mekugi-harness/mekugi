//! Prepare a disposable JavaScript module at a real expression boundary.
//! The parser identifies syntax, never path values, regexes or edit results.

use std::ops::Range;
use std::time::Duration;
use std::time::Instant;

use tree_sitter::InputEdit;
use tree_sitter::Node;
use tree_sitter::ParseOptions;
use tree_sitter::Parser;
use tree_sitter::Point;
use tree_sitter::Tree;

const STOP: &str = "import.meta.stop()";
const MAX_NESTING: usize = 128;

/// A closed argument may still need a synthetic call to refresh a visible
/// write. Only an open data literal can admit a new target.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceState {
    Growing,
    Incomplete,
    Complete,
}

pub(super) struct SourcePlanner {
    pub(super) state: SourceState,
    parser: Parser,
    tree: Option<Tree>,
}

impl Default for SourcePlanner {
    fn default() -> Self {
        let mut parser = Parser::new();
        let _ = parser.set_language(&tree_sitter_javascript::LANGUAGE.into());
        Self {
            parser,
            tree: None,
            state: SourceState::Incomplete,
        }
    }
}

impl SourcePlanner {
    /// Successive revisions of this cell append bytes to the same source.
    pub(super) fn plan(&mut self, source: &str) -> Option<String> {
        self.state = SourceState::Incomplete;
        let deadline = Instant::now() + Duration::from_millis(100);
        let tree = parse(&mut self.parser, self.tree.take(), source, deadline)?;
        let root = tree.root_node();
        let program = if !root.has_error() {
            self.state = SourceState::Complete;
            render(source, frontier_edits(root, source, ""))
        } else {
            let mut frontier = Frontier::default();
            frontier.inspect(root, 0).and_then(|()| {
                // Complete syntax first. If a value is missing, a private,
                // nonreturning stop may occupy its position, never a JS value.
                for ending in ["", STOP] {
                    if let Some(program) =
                        frontier.program(&mut self.parser, &tree, source, ending, deadline)
                    {
                        if ending.is_empty()
                            && matches!(frontier.open.last(), Some('"' | '\'' | '`'))
                        {
                            self.state = SourceState::Growing;
                        }
                        return Some(program);
                    }
                }
                // A split keyword, member name or escape might not admit
                // either repair. Replay through the last real boundary with
                // its enclosing control flow still present.
                // An unfinished static property must not turn a generated
                // stop into a property lookup on an authored object.
                if let Some(prefix) = source.strip_suffix('.')
                    && let Some(program) = frontier.program(
                        &mut self.parser,
                        &tree,
                        prefix,
                        "[import.meta.stop()]",
                        deadline,
                    )
                {
                    return Some(program);
                }
                let (end, open, ending) = frontier.boundary?;
                // Truncating a binding could expose a global in earlier code
                // that is actually shadowed throughout this scope.
                if frontier.binding.is_some_and(|start| start >= end) {
                    return None;
                }
                let prefix = &source[..end];
                let boundary = Frontier {
                    open,
                    ..Frontier::default()
                };
                boundary.program(&mut self.parser, &tree, prefix, ending, deadline)
            })
        };
        self.tree = Some(tree);
        program
    }
}

fn parse(parser: &mut Parser, old: Option<Tree>, source: &str, deadline: Instant) -> Option<Tree> {
    let old = old.and_then(|mut tree| {
        let root = tree.root_node();
        let start_byte = root.end_byte();
        let start_position = root.end_position();
        let added = source.get(start_byte..)?;
        let mut new_end_position = start_position;
        for fragment in added.split_inclusive('\n') {
            if fragment.ends_with('\n') {
                new_end_position.row += 1;
                new_end_position.column = 0;
            } else {
                new_end_position.column += fragment.len();
            }
        }
        tree.edit(&InputEdit {
            start_byte,
            old_end_byte: start_byte,
            new_end_byte: source.len(),
            start_position,
            old_end_position: start_position,
            new_end_position,
        });
        Some(tree)
    });
    let mut expired = |_: &tree_sitter::ParseState| Instant::now() >= deadline;
    let tree = parser.parse_with_options(
        &mut |offset, _: Point| &source.as_bytes()[offset..],
        old.as_ref(),
        Some(ParseOptions::new().progress_callback(&mut expired)),
    );
    if tree.is_none() {
        parser.reset();
    }
    tree
}

/// Tree-sitter error recovery can flatten the open syntactic spine. Walk
/// its tokens, skipping already parsed subtrees (including comments, regexes
/// and strings). Only the grammar, not a second JS lexer, recognizes tokens.
#[derive(Default)]
struct Frontier {
    open: Vec<char>,
    boundary: Option<(usize, Vec<char>, &'static str)>,
    binding: Option<usize>,
}

impl Frontier {
    fn inspect(&mut self, node: Node<'_>, depth: usize) -> Option<()> {
        if depth > MAX_NESTING || self.open.len() > MAX_NESTING {
            return None;
        }
        if node.is_missing() {
            return Some(());
        }
        if node.has_error() && node.child_count() > 0 {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                self.inspect(child, depth + 1)?;
            }
        } else {
            // Recovery may tokenize the text of an unterminated template
            // as JavaScript. Verify its actual closing token in the repaired
            // tree. Punctuation in the text does not nest expressions.
            if self
                .open
                .last()
                .is_some_and(|c| matches!(c, '\'' | '"' | '`'))
                && node.kind() != "${"
            {
                return Some(());
            }
            match node.kind() {
                "(" => self.open.push(')'),
                "[" => self.open.push(']'),
                "{" | "${" => self.open.push('}'),
                "\"" => self.open.push('"'),
                "'" => self.open.push('\''),
                "`" => self.open.push('`'),
                ")" | "]" | "}" => {
                    if !node.kind().starts_with(self.open.pop()?) {
                        return None;
                    }
                }
                "class" | "function" | "var" | "let" | "const" | "import" => {
                    self.binding = Some(node.start_byte());
                }
                "="
                | ";"
                | "call_expression"
                | "await_expression"
                | "expression_statement"
                | "lexical_declaration"
                | "variable_declaration"
                | "statement_block"
                | "if_statement"
                | "try_statement" => {
                    let (end, open, ending) = self.boundary.get_or_insert_with(Default::default);
                    *end = node.end_byte();
                    *ending = if node.kind() == "=" { STOP } else { "" };
                    open.clone_from(&self.open);
                }
                _ => {}
            }
        }
        Some(())
    }

    fn program(
        &self,
        parser: &mut Parser,
        tree: &Tree,
        prefix: &str,
        ending: &str,
        deadline: Instant,
    ) -> Option<String> {
        if Instant::now() >= deadline || prefix.is_empty() {
            return None;
        }
        let mut candidate = prefix.to_owned();
        candidate.push_str(ending);
        let mut closes = Vec::with_capacity(self.open.len());
        for &close in self.open.iter().rev() {
            if closes.is_empty() && !matches!(close, '"' | '\'' | '`') {
                // A trailing line comment must not consume the repair.
                candidate.push('\n');
            }
            closes.push(candidate.len());
            candidate.push(close);
        }
        // Reuse the raw parse only for an actual append (a fallback omits
        // bytes from that source and may end at the same length by chance).
        let old = (prefix.len() == tree.root_node().end_byte()).then(|| tree.clone());
        let mut repaired = parse(parser, old, &candidate, deadline)?;
        if repaired.root_node().has_error() && candidate.ends_with(')') {
            // An if/while condition can reach a write before its body is
            // supplied. Never run a made-up body or choose the condition.
            candidate.push_str("{import.meta.stop()}");
            repaired = parse(parser, Some(repaired), &candidate, deadline)?;
        }
        let root = repaired.root_node();
        if root.has_error() {
            return None;
        }
        if let Some(index) = ending.find("import")
            && root
                .descendant_for_byte_range(
                    prefix.len() + index,
                    prefix.len() + index + "import.meta".len(),
                )?
                .kind()
                != "meta_property"
        {
            return None;
        }
        let mut edits = frontier_edits(root, prefix, ending);
        let partial = partial_write(root, &candidate, prefix.len(), &closes);
        let partial_end = partial.map_or(0, |write| {
            edits.extend(write.guards);
            write.end
        });
        for index in closes {
            let token = root.descendant_for_byte_range(index, index + 1)?;
            if token.byte_range() != (index..index + 1)
                || token.kind() != &candidate[index..index + 1]
            {
                return None;
            }
            if index < partial_end {
                continue;
            }
            let parent = token.parent()?;
            let previous = std::iter::successors(token.prev_sibling(), Node::prev_sibling)
                .find(|node| !node.is_extra());
            let separator = match previous.map(|node| node.kind()) {
                Some("(" | "[" | "{" | ",") => "",
                _ => ",",
            };
            match parent.kind() {
                "string" => edits.push((parent.byte_range(), STOP.to_owned())),
                "template_string" => edits.push((index..index, format!("${{{STOP}}}"))),
                "arguments"
                | "array"
                | "parenthesized_expression"
                | "subscript_expression"
                | "template_substitution" => {
                    // Even a short-circuit that skipped an inner stop may
                    // not proceed beyond an artificial closing delimiter.
                    edits.push((index..index, format!("{separator}{STOP}")));
                }
                "statement_block" => {
                    edits.push((index..index, format!("\n;{STOP};")));
                    if parent.parent().is_some_and(|n| {
                        n.kind() == "try_statement"
                            && n.child_by_field_name("handler").is_none()
                            && n.child_by_field_name("finalizer").is_none()
                    }) {
                        edits.push((index + 1..index + 1, format!("finally{{{STOP}}}")));
                    }
                }
                "object" => {
                    edits.push((index..index, format!("{separator}...{STOP}")));
                }
                _ => return None,
            }
        }
        render(&candidate, edits)
    }
}

type Edit = (Range<usize>, String);

/// Authored access to the module metadata must not observe the preview hooks.
/// Stop when that value is reached, including for computed property names.
fn frontier_edits(root: Node<'_>, prefix: &str, ending: &str) -> Vec<Edit> {
    let mut edits: Vec<_> = prefix
        .match_indices("import")
        .filter_map(|(index, _)| {
            let keyword = root.descendant_for_byte_range(index, index + "import".len())?;
            let node = keyword.parent()?;
            (keyword.kind() == "import"
                && node.kind() == "meta_property"
                && node.end_byte() <= prefix.len())
            .then(|| (node.byte_range(), STOP.to_owned()))
        })
        .collect();
    let end = prefix.trim_end().len();
    // A real semicolon or closing block commits an abrupt transfer. An
    // artificial one must not return from a hoisted function or break out
    // of a loop and run authored code beyond the frontier.
    let Some(mut node) = end
        .checked_sub(1)
        .and_then(|i| root.descendant_for_byte_range(i, end))
    else {
        return edits;
    };
    let terminal = node;
    // The grammar also accepts scripts, where "await" can be a bare name.
    // A split identifier at the very end is not a resolved value or member.
    if node.kind() == "identifier"
        && ((end == prefix.len() && ending.is_empty())
            || matches!(
                prefix.get(node.byte_range()),
                Some("await" | "let" | "yield")
            ))
        && let Some(parent) = node.parent()
        && parent.child_by_field_name("name") != Some(node)
        && !matches!(
            parent.kind(),
            "formal_parameters" | "required_parameter" | "arrow_function"
        )
    {
        edits.push((node.byte_range(), STOP.to_owned()));
    } else if node.kind() == "property_identifier"
        && end == prefix.len()
        && ending.is_empty()
        && let Some(parent) = node.parent()
        && parent.kind() == "member_expression"
        && let Some(dot) = node.prev_sibling()
    {
        let optional = if dot.kind() == "optional_chain" {
            "?."
        } else {
            ""
        };
        edits.push((dot.start_byte()..end, format!("{optional}[{STOP}]")));
    }
    loop {
        if matches!(
            node.kind(),
            "return_statement" | "throw_statement" | "yield_expression"
        ) && node.end_byte() > end
            && let Some(value) = node.named_child(0)
        {
            // Even a skipped provisional write (false && write(...)) cannot
            // complete this still-open return and resume its caller.
            edits.push((value.start_byte()..value.start_byte(), "(".to_owned()));
            edits.push((value.end_byte()..value.end_byte(), format!(",{STOP})")));
        }
        if node.end_byte() != end {
            let Some(parent) = node.parent() else { break };
            node = parent;
            continue;
        }
        if terminal.kind() == "identifier"
            && let Some(prev) = node.prev_named_sibling()
            && prev.kind() == "try_statement"
            && prev.child_by_field_name("handler").is_none()
            && prev.child_by_field_name("finalizer").is_none()
        {
            let at = prev.end_byte();
            edits.push((at..at, format!("finally{{{STOP}}}")));
        }
        match node.kind() {
            "try_statement"
                if node.child_by_field_name("handler").is_none()
                    && node.child_by_field_name("finalizer").is_none() =>
            {
                edits.push((end..end, format!("finally{{{STOP}}}")));
            }
            "variable_declarator"
                if node.child_by_field_name("value").is_none()
                    && node
                        .parent()
                        .and_then(|n| n.child(0))
                        .is_some_and(|keyword| keyword.kind() == "const") =>
            {
                edits.push((end..end, format!("={STOP}")));
            }
            "return_statement" | "throw_statement" | "yield_expression"
                if !prefix[..end].ends_with(';') =>
            {
                if let Some(value) = node.named_child(0) {
                    edits.push((value.start_byte()..value.start_byte(), "(".to_owned()));
                    edits.push((end..end, format!(",{STOP})")));
                } else if !prefix[end..].contains(['\r', '\n']) {
                    edits.push((end..end, format!(" {STOP}")));
                }
            }
            "continue_statement" | "break_statement" if !prefix[..end].ends_with(';') => {
                edits.push((node.byte_range(), STOP.to_owned()));
            }
            _ => {}
        }
        let Some(parent) = node.parent() else { break };
        node = parent;
    }
    edits
}

fn render(source: &str, mut edits: Vec<Edit>) -> Option<String> {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut result = String::with_capacity(source.len());
    let mut offset = 0;
    for (range, replacement) in edits {
        result.push_str(source.get(offset..range.start)?);
        result.push_str(&replacement);
        offset = range.end;
    }
    result.push_str(&source[offset..]);
    Some(result)
}

struct PartialWrite {
    guards: Vec<Edit>,
    end: usize,
}

/// Only a growing string reaching the data argument can synthesize a write.
/// The isolated host authenticates the writer before evaluating arguments.
/// A replacement may also grow inside a replaceFile expression callback.
fn partial_write(
    root: Node<'_>,
    source: &str,
    frontier: usize,
    closes: &[usize],
) -> Option<PartialWrite> {
    let &first = closes.first()?;
    let token = root.descendant_for_byte_range(first, first + 1)?;
    let parent = token.parent()?;
    let mut value = if first == frontier && matches!(parent.kind(), "string" | "template_string") {
        parent
    } else if parent.kind() == "arguments" && token.kind() == ")" {
        // A real delimiter can finish an opaque data expression before the
        // call itself is complete. A trailing comma starts options instead.
        let data = token.prev_sibling()?;
        if data.end_byte() > frontier
            || !source[..data.end_byte()].ends_with(['"', '\'', '`', ')', ']', '}'])
        {
            return None;
        }
        data
    } else {
        return None;
    };
    let mut guards = Vec::new();
    let mut transform = false;
    loop {
        let parent = value.parent()?;
        if transform && !matches!(parent.kind(), "arguments" | "parenthesized_expression") {
            return None;
        }
        match parent.kind() {
            "arrow_function" if parent.child_by_field_name("body")? == value => {
                transform = true;
            }
            "parenthesized_expression" | "template_string" | "template_substitution" => {}
            "binary_expression"
                if parent.child_by_field_name("operator")?.kind() == "+"
                    && parent.child_by_field_name("right")? == value => {}
            "arguments" => {
                let call = parent.parent()?;
                let callee = call.child_by_field_name("function")?;
                let mut cursor = parent.walk();
                let args: Vec<_> = parent
                    .named_children(&mut cursor)
                    .filter(|n| !n.is_extra())
                    .collect();
                let (last, earlier) = args.split_last()?;
                if *last != value {
                    return None;
                }
                // Looking up the actual function in the isolate, before its
                // arguments, keeps builtin aliases and shadowed names distinct.
                let mut target = callee;
                while target.kind() == "parenthesized_expression" {
                    target = target.named_child(0)?;
                }
                match target.kind() {
                    "member_expression" | "subscript_expression" => {
                        let receiver = target.child_by_field_name("object")?;
                        if receiver.kind() == "super" {
                            return None;
                        }
                        let start = target.start_byte()..receiver.start_byte();
                        let end = receiver.end_byte()..target.end_byte();
                        if let Some(property) = target.child_by_field_name("property") {
                            if property.kind() != "property_identifier" {
                                return None;
                            }
                            let key = property.utf8_text(source.as_bytes()).ok()?;
                            let writer = match (key, earlier.len(), transform) {
                                ("writeFile", 1, false) => Some(("import.meta.write(", ")")),
                                ("replaceFile", 2, false) => {
                                    Some(("import.meta.replaceFile(", ",false)"))
                                }
                                ("replaceFile", 1, true) => {
                                    Some(("import.meta.replaceFile(", ",true)"))
                                }
                                _ => None,
                            };
                            if let Some((hook, close)) = writer
                                && earlier.iter().all(|arg| arg.kind() != "spread_element")
                            {
                                guards.push((start, hook.to_owned()));
                                guards.push((end, close.to_owned()));
                                return Some(PartialWrite {
                                    guards,
                                    end: parent.end_byte(),
                                });
                            }
                            guards.push((start, "import.meta.member(".to_owned()));
                            guards.push((end, format!(r#","{key}")"#)));
                        } else {
                            // An optional subscript may skip evaluation of its
                            // key. Do not independently run that expression.
                            if target.child_by_field_name("optional_chain").is_some() {
                                return None;
                            }
                            let key = target.child_by_field_name("index")?;
                            guards.push((start, "import.meta.member(".to_owned()));
                            guards.push((end.start..key.start_byte(), ",(".to_owned()));
                            guards.push((key.end_byte()..end.end, "))".to_owned()));
                        }
                    }
                    "import" | "super" => return None,
                    // Calling eval through a wrapper would change its scope.
                    "identifier" if target.utf8_text(source.as_bytes()).ok()? == "eval" => {
                        return None;
                    }
                    _ => {
                        guards.push((
                            callee.start_byte()..callee.start_byte(),
                            "import.meta.call(".to_owned(),
                        ));
                        guards.push((callee.end_byte()..callee.end_byte(), ")".to_owned()));
                    }
                }
                if transform {
                    // An incomplete callback is only runnable as a replaceFile transform.
                    return None;
                }
                value = call;
                continue;
            }
            _ => return None,
        }
        value = parent;
    }
}

#[cfg(test)]
#[path = "preview_source_tests.rs"]
mod tests;
