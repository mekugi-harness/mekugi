//! Lower a single mekugi-ui body to inert renderer data. Tree-sitter only
//! recognizes syntax. No source from the body runs in a JavaScript engine.

#[cfg(test)]
mod compiler_tests;
mod components;
mod expressions;
mod scan;
mod stream;
mod template;
mod view;
mod visual;

use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;
pub use stream::StreamingCompiler;
use tree_sitter::Node;
use tree_sitter::ParseOptions;
use tree_sitter::Parser;
use tree_sitter::Point;
use tree_sitter::Tree;
pub(crate) use visual::family;

const SYNTAX: &str = "Expected const declarations or JSX components";
const MAX_DECLARATIONS: usize = 64;
// Keep a mapped component's local parameter distinct from captured bindings.
// '#' cannot start a user-declared identifier.
const TEMPLATE_ROW: &str = "#row";

// Source slices live only through lowering one complete unit. Keep the
// environment and all work allowances for the lifetime of the block.
#[derive(Default)]
struct Program {
    invocations: BTreeMap<String, u64>,
    declared: BTreeSet<String>,
    setters: BTreeMap<String, String>,
    state: BTreeMap<String, Value>,
    bindings: Vec<(String, Value)>,
    columns: BTreeMap<String, Arc<[String]>>,
    work: usize,
    copied_bytes: usize,
    // Complete units preceding the current parse, excluding synthetic tags.
    lines: usize,
    offset: usize,
    // Byte positions of Code Mode's template holes, in binding order.
    slots: Vec<usize>,
}

struct Compiler<'a> {
    source: &'a str,
    program: &'a mut Program,
    row: Option<&'a str>,
    prefix: usize,
}

/// Compile the contents of one mekugi-ui fence, without the fence delimiters.
/// The returned JSON fits in the figure transport and a single Markdown line.
pub fn compile_ui(source: &str) -> Result<String, String> {
    compile_ui_counted(source, &mut BTreeMap::new())
}

/// Count authored components only after the complete block passes validation.
pub fn compile_ui_counted(
    source: &str,
    counts: &mut BTreeMap<String, u64>,
) -> Result<String, String> {
    compile_ui_template(source, Vec::new(), counts)
}

/// Compile a Code Mode template. The first bindings are the substituted
/// JSON values. Each offset locates the corresponding inserted identifier,
/// not similarly named text written by the author.
pub fn compile_ui_template(
    source: &str,
    slots: Vec<usize>,
    counts: &mut BTreeMap<String, u64>,
) -> Result<String, String> {
    let mut compiler = StreamingCompiler::default();
    compiler.program.slots = slots;
    compiler.ingest(source)?;
    let view = compiler.finish()?;
    for (key, n) in compiler.program.invocations {
        *counts.entry(key).or_default() += n;
    }
    Ok(view)
}

/// Recover the last usable prefix of an interrupted or invalid block.
/// Return its frozen view and the byte offset of the unshown source, so
/// the caller can display the remainder as code. Never persist placeholders.
pub fn recover_ui(source: &str) -> Option<(String, usize)> {
    let mut compiler = StreamingCompiler::default();
    if compiler.ingest(source).is_ok() {
        // A bad final text node must not erase an earlier checkpoint.
        let _ = compiler.finish_text();
    }
    compiler.recovered()
}

#[derive(Default)]
struct Syntax {
    parser: Option<Parser>,
    batches: usize,
}

impl Syntax {
    fn parse(&mut self, source: &str) -> Result<Tree, String> {
        let parser = self.parser.get_or_insert_with(Parser::new);
        if parser.language().is_none() {
            parser
                .set_language(&tree_sitter_javascript::LANGUAGE.into())
                .map_err(|err| err.to_string())?;
        }
        let mut stop = |_: &tree_sitter::ParseState| {
            self.batches += 1;
            self.batches > 10_000
        };
        let tree = parser
            .parse_with_options(
                &mut |offset, _: Point| &source.as_bytes()[offset..],
                None,
                Some(ParseOptions::new().progress_callback(&mut stop)),
            )
            .ok_or("UI source is too complex")?;
        if tree.root_node().has_error() {
            return Err(SYNTAX.into());
        }
        Ok(tree)
    }
}

impl Compiler<'_> {
    fn declarations(&mut self, tree: &Tree) -> Result<(), String> {
        let root = tree.root_node();
        for statement in root.named_children(&mut root.walk()) {
            match statement.kind() {
                "empty_statement" | "comment" => {}
                "lexical_declaration" if field(statement, "kind")?.kind() == "const" => {
                    for declaration in statement.named_children(&mut statement.walk()) {
                        self.declaration(declaration)?;
                    }
                }
                _ => return Err(SYNTAX.into()),
            }
        }
        Ok(())
    }
}

fn field<'t>(node: Node<'t>, name: &str) -> Result<Node<'t>, String> {
    node.child_by_field_name(name).ok_or_else(|| SYNTAX.into())
}

fn only_child(node: Node<'_>) -> Result<Node<'_>, String> {
    if node.named_child_count() != 1 {
        return Err("Expected one expression".into());
    }
    node.named_child(0).ok_or_else(|| SYNTAX.into())
}

fn argument(call: Node<'_>) -> Result<Node<'_>, String> {
    let args = field(call, "arguments")?;
    if call.kind() != "call_expression"
        || call.child_by_field_name("optional_chain").is_some()
        || args.kind() != "arguments"
    {
        return Err("Expected a direct call".into());
    }
    only_child(args)
}

fn check_key(name: &str) -> Result<(), String> {
    if matches!(
        name,
        "constructor" | "prototype" | "__proto__" | "ref" | "op"
    ) || name.starts_with("$serde_json::")
    {
        return Err(format!("Reserved UI name: {name}"));
    }
    Ok(())
}

impl<'a> Compiler<'a> {
    fn text(&self, node: Node<'_>) -> &'a str {
        &self.source[node.byte_range()]
    }

    fn identifier(&self, node: Node<'_>) -> Result<&'a str, String> {
        let name = self.text(node);
        check_key(name)?;
        if node.kind() != "identifier" || name == "useState" || name.contains('\\') {
            return Err("Expected a local identifier".into());
        }
        Ok(name)
    }

    fn declare(&mut self, node: Node<'_>) -> Result<&'a str, String> {
        let name = self.identifier(node)?;
        if !self.program.declared.insert(name.to_owned()) {
            return Err(format!("Duplicate UI declaration: {name}"));
        }
        Ok(name)
    }

    fn declaration(&mut self, declaration: Node<'_>) -> Result<(), String> {
        if self.program.bindings.len() + self.program.state.len() >= MAX_DECLARATIONS {
            return Err(format!("UI exceeds {MAX_DECLARATIONS} declarations"));
        }
        let name = field(declaration, "name")?;
        let value = field(declaration, "value")?;
        if name.kind() == "identifier" {
            let expr = self.expression(value)?;
            let name = self.declare(name)?;
            if let Some(columns) = self.columns(value) {
                self.program.columns.insert(name.to_owned(), columns);
            }
            self.program.bindings.push((name.to_owned(), expr));
            return Ok(());
        }
        if name.kind() != "array_pattern"
            || name.child_count() != 5
            || name.named_child_count() != 2
            || !matches!(
                self.text(field(value, "function")?),
                "useState" | "React.useState"
            )
        {
            return Err("Expected const [value, setter] = useState(scalar)".into());
        }
        let initial = self.literal(argument(value)?)?;
        if initial.is_array() || initial.is_object() {
            return Err("State requires a scalar literal".into());
        }
        let state = self.declare(name.named_child(0).ok_or(SYNTAX)?)?;
        let setter = self.declare(name.named_child(1).ok_or(SYNTAX)?)?;
        self.program
            .setters
            .insert(setter.to_owned(), state.to_owned());
        self.program.state.insert(state.to_owned(), initial);
        Ok(())
    }
}
