//! Composes Code Mode descriptions, retaining runtime-owned tool declarations.
//! Exec templates substitute only the documented literal placeholders.

use codex_protocol::ToolName;
use codex_protocol::openai_models::CodeModeToolMessages;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use crate::PUBLIC_TOOL_NAME;
use crate::json_schema_types::render_json_schema_to_typescript;
use crate::json_schema_types::render_json_schema_to_typescript_with_budget;

const MAX_JS_SAFE_INTEGER: u64 = (1_u64 << 53) - 1;
const DEFERRED_NESTED_TOOLS_GUIDANCE: &str = r#"Some deferred nested tools may be omitted from this description. They are still available on the global `tools` object and listed in `ALL_TOOLS`.
To find one, filter `ALL_TOOLS` by `name` and `description`.

Tool availability can change between calls."#;
const LEGACY_IMAGE_HELPER_DESCRIPTION: &str = r#"`image(imageUrlOrItem: string | { image_url: string; detail?: "auto" | "low" | "high" | "original" | null } | ImageContent, detail?: "auto" | "low" | "high" | "original" | null)`: Append a base64 `data:` image URL or MCP `ImageContent` block (`detail` overrides `_meta["codex/imageDetail"]`)."#;
const UNIFIED_IMAGE_HELPER_DESCRIPTION: &str = r#"`image(imageUrlOrItem: string | { image_url: string } | ImageContent)`: Append a base64 `data:` image URL or MCP `ImageContent` block."#;
const EXEC_PRAGMA: &str = r#"Optional first-line pragma: `// @exec: {"yield_time_ms": 10000, "max_output_tokens": 1000}` (defaults: {{ default_exec_yield_time_ms }} ms cell wait, 10000 output tokens; shell waits pause the cell timer)."#;
const EXEC_INTRO: &str = r#"Run JavaScript code to orchestrate/compose tool calls
- Submit raw JavaScript (no JSON, quoted source, or fences; async module in a fresh V8 isolate; no Node, network, console, or `process`; unawaited promises are discarded). Use `String.raw` for scripts and {{ script_data }} for data.
- Call nested tools on `tools` by normalized name (e.g. `await tools.exec_command(...)`).
- Locate symbols/outline (`mfinspect`) before reading bodies (`mcat`); read only needed ranges (don't dump every matched file). Batch independent reads or edits (`await Promise.allSettled(...)`) and chain related short shell/git commands (`&&`/`;`) in one call instead of per-item loops; give each long-running/test job its own shell call so it can be cancelled independently, and overlap background runs with other work or `wait_command` in the same cell when nothing else can proceed.
- Filter large results in JS; print each result once."#;
const NATIVE_SHELL: &str = r#"Keep short commands inline; write and run substantial reusable scripts in `SESSION_TMP` in one call.
- {{ exec_pragma }}
- Large shell commands return a tail, `total_lines`, and `log_path` for `rg`/`mcat`. Keep stdout/stderr attached.
- Prefer command links to copying output: `[label](mekugi:run/<id>#L12-L18)` (range optional)."#;
const EXEC_GLOBALS: &str = r#"- Global helpers:
- `exit()`: End the script immediately.
- `text(value)`: Append text (non-strings default to `JSON.stringify`).
- {{ image_helper }}"#;
const MEDIA_GLOBALS: &str = r#"- `audio(audioUrlOrItem: string | { audio_url: string } | AudioContent)`: Append a base64 `data:` audio URL or MCP `AudioContent` block.
- `generatedImage(result: { image_url: string; output_hint?: string })`: Append an image-generation result (no HTTP(S) URLs)."#;
const SESSION_GLOBALS: &str = r#"- `ui` tagged template emits a view (returns undefined): `` ui`const rows=${data}; <Table data={rows}/>` ``. `text(ui.help())`.
- `cd(path)`: Switch thread cwd for multi-step work (e.g. entering a worktree or another repo). Applies to later steps and resume only after the cell succeeds (once per cell; relative or absolute; finish shells and other cells first). Use `workdir` only for a one-off command.
- `store(key: string, value: any)` / `load(key: string)`: Persist serializable values across `exec` calls in this session."#;

fn exec_description_template() -> String {
    let intro = EXEC_INTRO.replace("{{ script_data }}", "argv/stdin");
    format!(
        "{intro} {NATIVE_SHELL}\n\n{EXEC_GLOBALS}\n{MEDIA_GLOBALS}\n{SESSION_GLOBALS}\n{{{{ all_tools }}}}"
    )
}

/// The ACP transport supplies its own budgets and tool list.
/// Unlike native deferred tools, every nested call needs its signature here.
pub fn acp_exec_description(tools: &[ToolDefinition]) -> String {
    let intro = EXEC_INTRO.replace("{{ script_data }}", "files or shell redirection");
    let globals = EXEC_GLOBALS.replace("{{ image_helper }}", UNIFIED_IMAGE_HELPER_DESCRIPTION);
    let mut sections = vec![
        format!("{intro}\n\n{globals}\n{SESSION_GLOBALS}\n{SIGNATURE_ALL_TOOLS}"),
        FS_DESCRIPTION.replace("turn cwd", "the cell `workdir` or session cwd"),
    ];
    for tool in tools {
        let heading = render_tool_heading(&normalize_code_mode_identifier(&tool.name), &tool.name);
        let sample = render_code_mode_sample_for_definition(tool);
        sections.push(format!("{heading}\n{sample}"));
    }
    sections.join("\n\n")
}

const LEGACY_ALL_TOOLS: &str =
    "- `ALL_TOOLS`: metadata for the enabled nested tools as `{ name, description }` entries.";
const SIGNATURE_ALL_TOOLS: &str = "- `ALL_TOOLS`: metadata for the enabled nested tools as `{ name, description, signature }` entries.";
const FS_DESCRIPTION: &str = r#"### `fs`
Use global `fs` instead of shell/Python for edits you author and for removals instead of shell `rm -f`/`rm -rf` (Node.js `fs/promises` semantics, relative to turn cwd). `fs.readFile` is for loading content to edit/write, not for general file reading (use `mfinspect`/`mcat`/`rg`):
`readFile(path, "utf8" | "base64" | { encoding: "utf8" | "base64" })`, `writeFile(path, data: string | Uint8Array, "utf8" | "base64" | { encoding?, flag?: "w" | "wx", mode? }?)`, `rename(oldPath, newPath)`, `copyFile(src, dest)`, `rm(path, { recursive?, force? }?)`, `mkdir(path, { recursive?, mode? }?)`, `chmod(path, mode)`.
`await utils.updateJson(path, updater)` reads JSON and writes the callback’s returned value through `fs`.
Use `utils.replaceText(content, oldText, newText, { expected?: number, start?: number, end?: number }?)` for literal replacements; optional 1-based inclusive `start`/`end` lines bound the search window, and on mismatch from `expected` (default 1) or invalid bounds it records an error and returns `content` unchanged so later edits still run.
`await utils.replaceFile(path, transform)` edits UTF-8 via a sync or async string transform, skipping unchanged writes. Shorthand `await utils.replaceFile(path, oldText, newText, opts?)` uses the same literal checks."#;
const WAIT_DESCRIPTION_TEMPLATE: &str = r#"- Use `wait` only after `exec` returns `Script running with cell ID ...`.
  Only pass a JavaScript cell ID.
- Each wait returns only new output. Reuse the same `cell_id` after another
  yield; completion or termination returns the final result and closes the cell."#;
// Based off of https://modelcontextprotocol.io/specification/draft/schema#calltoolresult
const MCP_TYPESCRIPT_PREAMBLE: &str = r#"type Role = "user" | "assistant";
type MetaObject = Record<string, unknown>;
type Annotations = {
  audience?: Role[];
  priority?: number;
  lastModified?: string;
};
type Icon = {
  src: string;
  mimeType?: string;
  sizes?: string[];
  theme?: "light" | "dark";
};
type TextResourceContents = {
  uri: string;
  mimeType?: string;
  _meta?: MetaObject;
  text: string;
};
type BlobResourceContents = {
  uri: string;
  mimeType?: string;
  _meta?: MetaObject;
  blob: string;
};
type TextContent = {
  type: "text";
  text: string;
  annotations?: Annotations;
  _meta?: MetaObject;
};
type ImageContent = {
  type: "image";
  data: string;
  mimeType: string;
  annotations?: Annotations;
  _meta?: MetaObject;
};
type AudioContent = {
  type: "audio";
  data: string;
  mimeType: string;
  annotations?: Annotations;
  _meta?: MetaObject;
};
type ResourceLink = {
  icons?: Icon[];
  name: string;
  title?: string;
  uri: string;
  description?: string;
  mimeType?: string;
  annotations?: Annotations;
  size?: number;
  _meta?: MetaObject;
  type: "resource_link";
};
type EmbeddedResource = {
  type: "resource";
  resource: TextResourceContents | BlobResourceContents;
  annotations?: Annotations;
  _meta?: MetaObject;
};
type ContentBlock =
  | TextContent
  | ImageContent
  | AudioContent
  | ResourceLink
  | EmbeddedResource;
type CallToolResult<TStructured = { [key: string]: unknown }> = {
  _meta?: MetaObject;
  content: ContentBlock[];
  isError?: boolean;
  structuredContent?: TStructured;
  [key: string]: unknown;
};"#;

pub const CODE_MODE_PRAGMA_PREFIX: &str = "// @exec:";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeModeToolKind {
    Function,
    Freeform,
}

/// The JS calling convention is independent of the host's JSON object schema.
/// In particular, optional properties can vary between turns and providers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsArguments {
    Standard,
    Empty,
    String(&'static str),
    WithOptions(&'static str),
}

impl JsArguments {
    pub fn for_tool(tool: &ToolName, kind: CodeModeToolKind) -> Self {
        if kind != CodeModeToolKind::Function {
            return Self::Standard;
        }
        if tool.is_default_namespace() {
            match tool.name.as_str() {
                "title" => return Self::String("title"),
                "send_message_to_user_async" => return Self::String("message"),
                "get_context_remaining" => return Self::Empty,
                "exec_command" => return Self::WithOptions("cmd"),
                "view_image" => return Self::WithOptions("path"),
                _ => {}
            }
        }
        if (tool.is_default_namespace() || tool.namespace.as_deref() == Some("collaboration"))
            && matches!(tool.name.as_str(), "inspect_agent" | "interrupt_agent")
        {
            return Self::String("target");
        }
        Self::Standard
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ToolDefinition {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pauses_cell_deadline: bool,
    pub name: String,
    pub tool_name: ToolName,
    pub description: String,
    pub kind: CodeModeToolKind,
    /// When present, ALL_TOOLS exposes this TypeScript signature separately from the description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    pub input_schema: Option<JsonValue>,
    /// Internal budget used while rendering the input declaration, before sending it to the host.
    #[serde(skip)]
    pub input_schema_max_bytes: Option<usize>,
    pub output_schema: Option<JsonValue>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolNamespaceDescription {
    pub name: String,
    pub description: String,
}

/// One complete tool definition or namespace instruction and its identity in an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecDefinition {
    /// Stable identity for diffing global, namespace and nested tool definitions.
    pub key: String,
    /// Complete rendered entry, including its heading, used to replace an earlier definition.
    pub description: String,
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ParsedExecSource {
    #[serde(skip)]
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yield_time_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<usize>,
    // An explicit null must not turn a recovery body into executable JS.
    #[serde(
        default,
        deserialize_with = "pragma_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub recover: Option<String>,
    // A missing ticket is a local call. A malformed one must never become local.
    #[serde(default, deserialize_with = "pragma_id", skip_serializing)]
    receipt: Option<String>,
}

fn pragma_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let id = String::deserialize(d)?;
    if id.trim().is_empty() {
        return Err(serde::de::Error::custom(
            "exec pragma requires a nonempty ID",
        ));
    }
    Ok(Some(id))
}

impl ParsedExecSource {
    /// Forward an admitted Devbox call with its execution options, never
    /// the routing ticket. Preserve the body verbatim, including raw diffs.
    pub fn into_tool_input(self) -> String {
        let options = serde_json::json!(&self);
        format!("{CODE_MODE_PRAGMA_PREFIX} {options}\n{}", self.code)
    }
}

/// Never interpret an in-progress recovery diff as a preview program.
pub fn can_preview_exec(first_line: &str) -> bool {
    parse_pragma(first_line)
        .is_ok_and(|pragma| pragma.is_none_or(|p| p.recover.is_none() && p.receipt.is_none()))
}

fn parse_pragma(first_line: &str) -> Result<Option<ParsedExecSource>, String> {
    let Some(directive) = first_line
        .trim_start()
        .strip_prefix(CODE_MODE_PRAGMA_PREFIX)
    else {
        return Ok(None);
    };
    let directive = directive.trim();
    if !directive.starts_with('{') {
        return Err("exec pragma must be a JSON object".to_string());
    }
    let pragma: ParsedExecSource =
        serde_json::from_str(directive).map_err(|err| format!("invalid exec pragma: {err}"))?;
    for (field, limit) in [
        ("yield_time_ms", pragma.yield_time_ms),
        (
            "max_output_tokens",
            pragma.max_output_tokens.map(|n| n as u64),
        ),
    ] {
        if limit.is_some_and(|n| n > MAX_JS_SAFE_INTEGER) {
            return Err(format!(
                "exec pragma field `{field}` must be a non-negative safe integer"
            ));
        }
    }
    Ok(Some(pragma))
}

pub fn parse_exec_source(input: &str) -> Result<ParsedExecSource, String> {
    let (parsed, receipt) = parse_exec_source_with_receipt(input)?;
    if receipt.is_some() {
        return Err("receipt is only supported by Mekugi Devbox".into());
    }
    Ok(parsed)
}

/// Devbox alone accepts a one-turn receipt alongside stock exec options.
pub fn parse_exec_source_with_receipt(
    input: &str,
) -> Result<(ParsedExecSource, Option<String>), String> {
    if input.trim().is_empty() {
        return Err("exec expects raw JavaScript source text (non-empty).".to_string());
    }

    let (first_line, rest) = input.split_once('\n').unwrap_or((input, ""));
    let Some(mut pragma) = parse_pragma(first_line)? else {
        return Ok((
            ParsedExecSource {
                code: input.to_owned(),
                ..Default::default()
            },
            None,
        ));
    };
    if rest.trim().is_empty() {
        return Err(if pragma.recover.is_some() {
            "exec recovery requires a diff on subsequent lines".to_string()
        } else {
            "exec pragma must be followed by JavaScript source on subsequent lines".to_string()
        });
    }
    pragma.code = rest.to_owned();
    let receipt = pragma.receipt.take();
    Ok((pragma, receipt))
}

pub fn is_code_mode_nested_tool(tool_name: &str) -> bool {
    tool_name != crate::PUBLIC_TOOL_NAME && tool_name != crate::WAIT_TOOL_NAME
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageDetailVisibility {
    Visible,
    Hidden,
}

/// Builds the full description and optionally collects stable entries in one rendering pass.
#[allow(clippy::too_many_arguments)]
pub fn build_exec_tool_description_and_definitions(
    enabled_tools: &[ToolDefinition],
    deferred_tools: &[ToolDefinition],
    namespace_descriptions: &BTreeMap<String, ToolNamespaceDescription>,
    default_exec_yield_time_ms: u64,
    image_detail_visibility: ImageDetailVisibility,
    incremental_exec_enabled: bool,
    catalog_format: crate::ToolCatalogFormat,
    messages: Option<&CodeModeToolMessages>,
) -> (String, Vec<ExecDefinition>) {
    let mut sections = Vec::new();
    let image_helper = match image_detail_visibility {
        ImageDetailVisibility::Visible => LEGACY_IMAGE_HELPER_DESCRIPTION,
        ImageDetailVisibility::Hidden => UNIFIED_IMAGE_HELPER_DESCRIPTION,
    };
    let all_tools = match catalog_format {
        crate::ToolCatalogFormat::Legacy => LEGACY_ALL_TOOLS,
        crate::ToolCatalogFormat::Structured => SIGNATURE_ALL_TOOLS,
    };
    let yield_time = default_exec_yield_time_ms.to_string();
    let render = |template: &str| {
        template
            .replace("{{ default_exec_yield_time_ms }}", &yield_time)
            .replace("{{ image_helper }}", image_helper)
    };
    if let Some(template) = messages
        .and_then(|messages| messages.exec.as_ref())
        .and_then(|exec| exec.description.as_deref())
    {
        let description = render(template);
        if !description.is_empty() {
            sections.push(description);
        }
        if catalog_format == crate::ToolCatalogFormat::Structured {
            sections.push(all_tools.to_string());
        }
    } else {
        let template = exec_description_template().replace("{{ exec_pragma }}", EXEC_PRAGMA);
        let description = render(&template).replace("{{ all_tools }}", all_tools);
        if !description.is_empty() {
            sections.push(description);
        }
    }
    let mut entries = Vec::new();
    sections.push(FS_DESCRIPTION.to_string());
    if incremental_exec_enabled {
        entries.push(ExecDefinition {
            key: "Global: fs".to_string(),
            description: FS_DESCRIPTION.to_string(),
        });
    }
    let default_guidance = DEFERRED_NESTED_TOOLS_GUIDANCE.to_string();
    let guidance = messages
        .and_then(|messages| messages.deferred_nested_tools_guidance.as_deref())
        .unwrap_or(&default_guidance);
    if !guidance.is_empty() {
        sections.push(guidance.to_string());
    }

    if !enabled_tools.is_empty() {
        let mut current_namespace: Option<&str> = None;
        let mut seen_namespaces = BTreeSet::new();
        let mut nested_tool_sections = Vec::with_capacity(enabled_tools.len());

        for tool in enabled_tools {
            let name = tool.name.as_str();
            let namespace_description = tool
                .tool_name
                .namespace
                .as_ref()
                .and_then(|namespace| namespace_descriptions.get(namespace));
            let next_namespace = namespace_description
                .map(|namespace_description| namespace_description.name.as_str());
            if let Some(namespace_description) = namespace_description {
                let namespace_description_text = namespace_description.description.trim();
                if !namespace_description_text.is_empty() {
                    let new_entry = incremental_exec_enabled
                        && seen_namespaces.insert(&namespace_description.name);
                    let new_group = next_namespace != current_namespace;
                    if new_entry || new_group {
                        let description = format!(
                            "## {}\n{namespace_description_text}",
                            namespace_description.name
                        );
                        if new_entry {
                            entries.push(ExecDefinition {
                                key: format!(
                                    "Namespace instructions: {}",
                                    namespace_description.name
                                ),
                                description: description.clone(),
                            });
                        }
                        if new_group {
                            nested_tool_sections.push(description);
                        }
                    }
                }
            }
            current_namespace = next_namespace;

            let global_name = normalize_code_mode_identifier(name);
            let heading = || render_tool_heading(&global_name, name);
            let (heading, nested_description) = match name {
                "title" if tool.tool_name.is_default_namespace() => {
                    let signature = render_code_mode_signature(tool);
                    (
                        format!("### `tools.{}`", signature.trim_end_matches(';')),
                        tool.description.clone(),
                    )
                }
                "schedule_wakeup" | "request_user_input_async" | "send_message_to_user_async" => {
                    (heading(), tool.description.clone())
                }
                _ => (heading(), render_code_mode_sample_for_definition(tool)),
            };
            let nested_description = nested_description.trim();
            let description = if nested_description.is_empty() {
                heading
            } else {
                format!("{heading}\n{nested_description}")
            };
            if incremental_exec_enabled {
                entries.push(ExecDefinition {
                    key: format!("Tool: tools.{global_name}"),
                    description: description.clone(),
                });
            }
            nested_tool_sections.push(description);
        }

        sections.push(nested_tool_sections.join("\n\n"));
    }

    let preamble = messages
        .and_then(|messages| messages.mcp_typescript_preamble.as_deref())
        .unwrap_or(MCP_TYPESCRIPT_PREAMBLE);
    if !preamble.is_empty() {
        sections.push(format!("Shared MCP Types:\n```ts\n{preamble}\n```"));
    }

    if !deferred_tools.is_empty() {
        let mut lines = Vec::with_capacity(deferred_tools.len() + 1);
        lines.push("### Deferred tools".to_string());
        for tool in deferred_tools {
            let global_name = normalize_code_mode_identifier(tool.name.as_str());
            let summary = deferred_tool_short_description(&tool.description);
            let summary = match JsArguments::for_tool(&tool.tool_name, tool.kind) {
                JsArguments::String(key) => format!("({key}: string) {summary}"),
                _ => summary,
            };
            if summary.is_empty() {
                lines.push(format!("- `tools.{global_name}`"));
            } else {
                lines.push(format!("- `tools.{global_name}`: {summary}"));
            }
        }
        let deferred_section = lines.join("\n");
        if incremental_exec_enabled {
            entries.push(ExecDefinition {
                key: "Deferred tools".to_string(),
                description: deferred_section.clone(),
            });
        }
        sections.push(deferred_section);
    }

    (sections.join("\n\n"), entries)
}

fn deferred_tool_short_description(description: &str) -> String {
    const MAX_SUMMARY_CHARS: usize = 160;
    let line = description
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .trim_start_matches('#')
        .trim();
    if line.chars().count() <= MAX_SUMMARY_CHARS {
        return line.to_string();
    }
    let mut out: String = line.chars().take(MAX_SUMMARY_CHARS - 3).collect();
    out.push_str("...");
    out
}

/// The private turn bridge uses the stock JS interface but requires a
/// receipt and cannot pause the provider deadline during nested calls.
pub fn turn_exec_template() -> String {
    exec_description_template()
        .replace("{{ exec_pragma }}", "Required first line: copy the current turn's // @exec: receipt pragma. Shell waits and approvals can yield; use wait with the returned cell ID and this turn's ticket.")
        .replace("{{ all_tools }}", LEGACY_ALL_TOOLS)
}

pub fn build_wait_tool_description() -> &'static str {
    WAIT_DESCRIPTION_TEMPLATE
}

pub fn normalize_code_mode_identifier(tool_key: &str) -> String {
    let mut identifier = String::new();

    for (index, ch) in tool_key.chars().enumerate() {
        let is_valid = if index == 0 {
            ch == '_' || ch == '$' || ch.is_ascii_alphabetic()
        } else {
            ch == '_' || ch == '$' || ch.is_ascii_alphanumeric()
        };

        if is_valid {
            identifier.push(ch);
        } else {
            identifier.push('_');
        }
    }

    if identifier.is_empty() {
        "_".to_string()
    } else {
        identifier
    }
}

pub fn augment_tool_definition(mut definition: ToolDefinition) -> ToolDefinition {
    if definition.name != PUBLIC_TOOL_NAME {
        definition.description = render_code_mode_sample_for_definition(&definition);
    }
    definition
}

pub fn enabled_tool_metadata(definition: &ToolDefinition) -> EnabledToolMetadata {
    EnabledToolMetadata {
        pauses_cell_deadline: definition.pauses_cell_deadline,
        tool_name: definition.tool_name.clone(),
        global_name: normalize_code_mode_identifier(&definition.name),
        description: definition.description.clone(),
        kind: definition.kind,
        signature: definition.signature.clone(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EnabledToolMetadata {
    pub pauses_cell_deadline: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    pub tool_name: ToolName,
    pub global_name: String,
    pub description: String,
    pub kind: CodeModeToolKind,
}

pub fn render_code_mode_sample(
    description: &str,
    tool_name: &str,
    input_name: &str,
    input_type: String,
    output_type: String,
) -> String {
    let signature = render_method_signature(
        tool_name,
        &format!("{input_name}: {input_type}"),
        &output_type,
    );
    render_description_with_signature(description, &signature)
}

fn render_code_mode_sample_for_definition(definition: &ToolDefinition) -> String {
    let signature = render_code_mode_signature(definition);
    render_description_with_signature(&definition.description, &signature)
}

fn render_description_with_signature(description: &str, signature: &str) -> String {
    format!(
        "{description}\n\nexec tool declaration:\n```ts\ndeclare const tools: {{ {signature} }};\n```"
    )
}

pub fn render_code_mode_signature(definition: &ToolDefinition) -> String {
    let render_input = |schema: &JsonValue| {
        render_json_schema_to_typescript_with_budget(
            schema,
            definition
                .input_schema_max_bytes
                .unwrap_or(crate::json_schema_types::DEFAULT_INPUT_SCHEMA_MAX_BYTES),
            /*show_numeric_bounds*/ true,
        )
    };
    let parameters = match JsArguments::for_tool(&definition.tool_name, definition.kind) {
        JsArguments::Empty => String::new(),
        JsArguments::String(key) => format!("{key}: string"),
        JsArguments::WithOptions(key) => {
            let mut params = format!("{key}: string");
            if let Some(mut schema) = definition.input_schema.clone()
                && let Some(fields) = schema
                    .get_mut("properties")
                    .and_then(JsonValue::as_object_mut)
            {
                fields.remove(key);
                if !fields.is_empty() {
                    if let Some(required) =
                        schema.get_mut("required").and_then(JsonValue::as_array_mut)
                    {
                        required.retain(|field| field != key);
                    }
                    params.push_str(&format!(", options?: {}", render_input(&schema)));
                }
            }
            params
        }
        JsArguments::Standard => match definition.kind {
            CodeModeToolKind::Function => {
                let input = definition
                    .input_schema
                    .as_ref()
                    .map(render_input)
                    .unwrap_or_else(|| "unknown".to_string());
                format!("args: {input}")
            }
            CodeModeToolKind::Freeform => "input: string".to_string(),
        },
    };
    let output_type = if let Some(structured_content_schema) =
        mcp_structured_content_schema(definition.output_schema.as_ref())
    {
        let structured_content_type = render_json_schema_to_typescript(structured_content_schema);
        if structured_content_type == "unknown" {
            "CallToolResult".to_string()
        } else {
            format!("CallToolResult<{structured_content_type}>")
        }
    } else {
        definition
            .output_schema
            .as_ref()
            .map(render_json_schema_to_typescript)
            .unwrap_or_else(|| "unknown".to_string())
    };
    render_method_signature(&definition.name, &parameters, &output_type)
}

fn render_method_signature(tool_name: &str, parameters: &str, output_type: &str) -> String {
    let tool_name = normalize_code_mode_identifier(tool_name);
    format!("{tool_name}({parameters}): Promise<{output_type}>;")
}

fn render_tool_heading(global_name: &str, raw_name: &str) -> String {
    if global_name == raw_name {
        format!("### `{global_name}`")
    } else {
        format!("### `{global_name}` (`{raw_name}`)")
    }
}

fn mcp_structured_content_schema(output_schema: Option<&JsonValue>) -> Option<&JsonValue> {
    let output_schema = output_schema?;
    let properties = output_schema
        .get("properties")
        .and_then(JsonValue::as_object)?;
    let content_schema = properties.get("content").and_then(JsonValue::as_object)?;
    if content_schema.get("type").and_then(JsonValue::as_str) != Some("array") {
        return None;
    }

    if content_schema
        .get("items")
        .and_then(JsonValue::as_object)
        .is_none_or(|items| items.get("type").and_then(JsonValue::as_str) != Some("object"))
    {
        return None;
    }

    if properties
        .get("isError")
        .and_then(JsonValue::as_object)
        .is_none_or(|schema| schema.get("type").and_then(JsonValue::as_str) != Some("boolean"))
    {
        return None;
    }

    if properties
        .get("_meta")
        .and_then(JsonValue::as_object)
        .is_none_or(|schema| schema.get("type").and_then(JsonValue::as_str) != Some("object"))
    {
        return None;
    }

    Some(
        properties
            .get("structuredContent")
            .unwrap_or(&JsonValue::Bool(true)),
    )
}

#[cfg(test)]
#[path = "description_override_tests.rs"]
mod description_override_tests;

#[cfg(test)]
mod tests {
    use super::CodeModeToolKind;
    use super::ImageDetailVisibility;
    use super::ParsedExecSource;
    use super::ToolDefinition;
    use super::ToolNamespaceDescription;
    use super::augment_tool_definition;
    use super::build_exec_tool_description_and_definitions;
    use super::normalize_code_mode_identifier;
    use super::parse_exec_source;
    use codex_protocol::ToolName;
    use pretty_assertions::assert_eq;
    use serde_json::Value as JsonValue;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn mcp_call_tool_result_schema(structured_content_schema: JsonValue) -> JsonValue {
        json!({
            "type": "object",
            "properties": {
                "content": {
                    "type": "array",
                    "items": {
                        "type": "object"
                    }
                },
                "structuredContent": structured_content_schema,
                "isError": { "type": "boolean" },
                "_meta": { "type": "object" }
            },
            "required": ["content"],
            "additionalProperties": false
        })
    }

    #[test]
    fn parse_exec_source_without_pragma() {
        assert_eq!(
            parse_exec_source("text('hi')").unwrap(),
            ParsedExecSource {
                code: "text('hi')".to_string(),
                yield_time_ms: None,
                max_output_tokens: None,
                recover: None,
                receipt: None,
            }
        );
    }

    #[test]
    fn parse_exec_source_with_pragma() {
        assert_eq!(
            parse_exec_source("// @exec: {\"yield_time_ms\": 10}\ntext('hi')").unwrap(),
            ParsedExecSource {
                code: "text('hi')".to_string(),
                yield_time_ms: Some(10),
                max_output_tokens: None,
                recover: None,
                receipt: None,
            }
        );
    }

    #[test]
    fn devbox_removes_only_the_ticket_before_native_execution() {
        let input = "// @exec: {\"receipt\":\"abc\",\"yield_time_ms\":0,\"recover\":\"r1\"}\n@@ 2\n-x\n+y\n";
        assert!(parse_exec_source(input).is_err());
        assert!(!super::can_preview_exec(r#"// @exec: {"receipt":"abc"}"#));
        let (source, ticket) = super::parse_exec_source_with_receipt(input).unwrap();
        assert_eq!(ticket.as_deref(), Some("abc"));
        assert_eq!(
            parse_exec_source(&source.into_tool_input()).unwrap(),
            parse_exec_source("// @exec: {\"yield_time_ms\":0,\"recover\":\"r1\"}\n@@ 2\n-x\n+y\n")
                .unwrap()
        );
        for bad in [
            r#"{"receipt":null}"#,
            r#"{"receipt":" "}"#,
            r#"{"receipt":"a","receipt":"b"}"#,
        ] {
            assert!(
                super::parse_exec_source_with_receipt(&format!("// @exec: {bad}\nrun()")).is_err()
            );
        }
    }

    #[test]
    fn recovery_preserves_the_raw_diff_and_option_overrides() {
        let diff = "@@ 2\r\n- `\n+ \\\n";
        let input = format!(
            "// @exec: {{\"recover\":\"r1\",\"yield_time_ms\":0,\"max_output_tokens\":99}}\r\n{diff}"
        );
        assert_eq!(
            parse_exec_source(&input).unwrap(),
            ParsedExecSource {
                code: diff.into(),
                yield_time_ms: Some(0),
                max_output_tokens: Some(99),
                recover: Some("r1".into()),
                receipt: None,
            }
        );
    }

    #[test]
    fn invalid_pragmas_never_fall_through_to_javascript() {
        for directive in [
            r#"{"recover":null}"#,
            r#"{"recover":123}"#,
            r#"{"recover":" "}"#,
            r#"{"recover":"a","recover":"b"}"#,
            r#"{"recover":"a","file":"b"}"#,
            r#"{"recover":"a","yield_time_ms":-1}"#,
            r#"{"recover":"a","max_output_tokens":9007199254740992}"#,
            r#"{"yield_time_ms":"1"}"#,
            r#"{"extra":true}"#,
            r#"{"code":"text(2)"}"#,
            "[]",
        ] {
            let input = format!("// @exec: {directive}\ntext(1)");
            assert!(parse_exec_source(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn normalize_identifier_rewrites_invalid_characters() {
        assert_eq!(
            "mcp__ologs__get_profile",
            normalize_code_mode_identifier("mcp__ologs__get_profile")
        );
        assert_eq!(
            "hidden_dynamic_tool",
            normalize_code_mode_identifier("hidden-dynamic-tool")
        );
    }

    #[test]
    fn augment_tool_definition_appends_typed_declaration() {
        let definition = ToolDefinition {
            name: "hidden_dynamic_tool".to_string(),
            tool_name: ToolName::plain("hidden_dynamic_tool"),
            description: "Test tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"],
                "additionalProperties": false
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(json!({
                "type": "object",
                "properties": { "ok": { "type": "boolean" } },
                "required": ["ok"]
            })),
        };

        let description = augment_tool_definition(definition).description;
        assert!(description.contains("declare const tools"));
        assert!(
            description.contains(
                "hidden_dynamic_tool(args: { city: string; }): Promise<{ ok: boolean; }>;"
            )
        );
    }

    #[test]
    fn augment_tool_definition_includes_property_descriptions_as_comments() {
        let definition = ToolDefinition {
            name: "weather_tool".to_string(),
            tool_name: ToolName::plain("weather_tool"),
            description: "Weather tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": {
                    "weather": {
                        "type": "array",
                        "description": "look up weather for a given list of locations",
                        "items": {
                            "type": "object",
                            "properties": {
                                "location": { "type": "string" }
                            },
                            "required": ["location"]
                        }
                    }
                },
                "required": ["weather"]
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(json!({
                "type": "object",
                "properties": {
                    "forecast": {
                        "type": "string",
                        "description": "human readable weather forecast"
                    }
                },
                "required": ["forecast"]
            })),
        };

        let description = augment_tool_definition(definition).description;
        assert!(description.contains(
            r#"weather_tool(args: {
  // look up weather for a given list of locations
  weather: Array<{ location: string; }>;
}): Promise<{
  // human readable weather forecast
  forecast: string;
}>;"#
        ));
    }

    #[test]
    fn code_mode_types_structured_content_result_refs() {
        let definition = ToolDefinition {
            name: "mcp__sample__search".to_string(),
            tool_name: ToolName::namespaced("mcp__sample__", "search"),
            description: "Search".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(mcp_call_tool_result_schema(json!({
                "type": "object",
                "properties": {
                    "results": {
                        "type": "array",
                        "items": { "$ref": "#/definitions/Result~1item~0v1" }
                    }
                },
                "required": ["results"],
                "additionalProperties": false,
                "definitions": {
                    "Result/item~v1": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "score": { "type": "number" }
                        },
                        "required": ["id", "score"],
                        "additionalProperties": false
                    }
                }
            }))),
        };

        let description = augment_tool_definition(definition).description;
        assert!(description.contains(
            "mcp__sample__search(args: {}): Promise<CallToolResult<{ results: Array<{ id: string; score: number; }>; }>>;"
        ));
    }

    #[test]
    fn code_mode_only_description_includes_nested_tools() {
        let (description, entries) = build_exec_tool_description_and_definitions(
            &[ToolDefinition {
                name: "foo".to_string(),
                tool_name: ToolName::plain("foo"),
                description: "bar".to_string(),
                kind: CodeModeToolKind::Function,
                input_schema: None,
                pauses_cell_deadline: false,
                signature: None,
                input_schema_max_bytes: None,
                output_schema: None,
            }],
            &[],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert!(entries.is_empty());
        assert!(description.contains(
            "### `foo`
bar"
        ));
        assert!(!description.contains("do not attempt to use any other tools directly"));
    }

    #[test]
    fn exec_description_omits_removed_runtime_helpers() {
        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &[],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert!(description.contains("`audio(audioUrlOrItem:"));
        assert!(description.contains("`generatedImage(result:"));
        assert!(!description.contains("setTimeout"));
        assert!(!description.contains("clearTimeout"));
        assert!(!description.contains("notify("));
        assert!(!description.contains("yield_control("));
    }

    #[test]
    fn code_mode_only_definitions_match_full_description() {
        let namespace_descriptions = BTreeMap::from([(
            "mcp__sample__".to_string(),
            ToolNamespaceDescription {
                name: "mcp__sample".to_string(),
                description: "Shared namespace guidance.".to_string(),
            },
        )]);
        let enabled_tools = [
            ToolDefinition {
                name: "mcp__sample__alpha-tool".to_string(),
                tool_name: ToolName::namespaced("mcp__sample__", "alpha-tool"),
                description: "First tool".to_string(),
                kind: CodeModeToolKind::Function,
                input_schema: Some(json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"],
                    "additionalProperties": false
                })),
                pauses_cell_deadline: false,
                signature: None,
                input_schema_max_bytes: None,
                output_schema: Some(mcp_call_tool_result_schema(json!({
                    "type": "object",
                    "properties": { "ok": { "type": "boolean" } },
                    "required": ["ok"],
                    "additionalProperties": false
                }))),
            },
            ToolDefinition {
                name: "mcp__sample__beta".to_string(),
                tool_name: ToolName::namespaced("mcp__sample__", "beta"),
                description: "Second tool".to_string(),
                kind: CodeModeToolKind::Function,
                input_schema: Some(json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                })),
                pauses_cell_deadline: false,
                signature: None,
                input_schema_max_bytes: None,
                output_schema: Some(mcp_call_tool_result_schema(json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }))),
            },
        ];
        let (description, entries) = build_exec_tool_description_and_definitions(
            &enabled_tools,
            &[],
            &namespace_descriptions,
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ true,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert_eq!(description.matches("## mcp__sample").count(), 1);
        assert!(description.contains("## mcp__sample\nShared namespace guidance."));
        assert!(description.contains(
            "declare const tools: { mcp__sample__alpha_tool(args: { city: string; }): Promise<CallToolResult<{ ok: boolean; }>>; };"
        ));
        assert!(description.contains(
            "declare const tools: { mcp__sample__beta(args: {}): Promise<CallToolResult<{}>>; };"
        ));

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.key.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Global: fs",
                "Namespace instructions: mcp__sample",
                "Tool: tools.mcp__sample__alpha_tool",
                "Tool: tools.mcp__sample__beta",
            ]
        );
        assert_eq!(entries[0].description, super::FS_DESCRIPTION);
        let catalog_start = description.find("## mcp__sample\n").unwrap();
        let mcp_types_start = description.find("\n\nShared MCP Types:").unwrap();
        assert!(mcp_types_start > catalog_start);
        assert_eq!(
            entries[1..]
                .iter()
                .map(|entry| entry.description.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
            &description[catalog_start..mcp_types_start]
        );

        // Full descriptions repeat a returning namespace heading; update entries keep one identity.
        let mut plain_tool = enabled_tools[1].clone();
        plain_tool.name = "plain".to_string();
        plain_tool.tool_name = ToolName::plain("plain");
        let (description, interleaved_entries) = build_exec_tool_description_and_definitions(
            &[
                enabled_tools[0].clone(),
                plain_tool,
                enabled_tools[1].clone(),
            ],
            &[],
            &namespace_descriptions,
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ true,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert_eq!(description.matches("## mcp__sample").count(), 2);
        assert_eq!(
            interleaved_entries
                .iter()
                .filter(|entry| entry.key.starts_with("Namespace instructions:"))
                .collect::<Vec<_>>(),
            vec![&entries[1]],
        );
    }

    #[test]
    fn code_mode_only_description_omits_empty_namespace_sections() {
        let namespace_descriptions = BTreeMap::from([(
            "mcp__sample__".to_string(),
            ToolNamespaceDescription {
                name: "mcp__sample".to_string(),
                description: String::new(),
            },
        )]);
        let (description, _) = build_exec_tool_description_and_definitions(
            &[ToolDefinition {
                name: "mcp__sample__alpha".to_string(),
                tool_name: ToolName::namespaced("mcp__sample__", "alpha"),
                description: "First tool".to_string(),
                kind: CodeModeToolKind::Function,
                input_schema: Some(json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                })),
                pauses_cell_deadline: false,
                signature: None,
                input_schema_max_bytes: None,
                output_schema: Some(mcp_call_tool_result_schema(json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }))),
            }],
            &[],
            &namespace_descriptions,
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );

        assert!(!description.contains("## mcp__sample"));
        assert!(description.contains("### `mcp__sample__alpha`"));
    }

    #[test]
    fn code_mode_only_description_renders_shared_mcp_types_once() {
        let first_tool = augment_tool_definition(ToolDefinition {
            name: "mcp__sample__alpha".to_string(),
            tool_name: ToolName::namespaced("mcp__sample__", "alpha"),
            description: "First tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(json!({
                "type": "object",
                "properties": {
                    "content": {
                        "type": "array",
                        "items": {
                            "type": "object"
                        }
                    },
                    "structuredContent": {
                        "type": "object",
                        "properties": {
                            "echo": { "type": "string" }
                        },
                        "required": ["echo"],
                        "additionalProperties": false
                    },
                    "isError": { "type": "boolean" },
                    "_meta": { "type": "object" }
                },
                "required": ["content"],
                "additionalProperties": false
            })),
        });
        let second_tool = augment_tool_definition(ToolDefinition {
            name: "mcp__sample__beta".to_string(),
            tool_name: ToolName::namespaced("mcp__sample__", "beta"),
            description: "Second tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(json!({
                "type": "object",
                "properties": {
                    "content": {
                        "type": "array",
                        "items": {
                            "type": "object"
                        }
                    },
                    "structuredContent": {
                        "type": "object",
                        "properties": {
                            "count": { "type": "integer" }
                        },
                        "required": ["count"],
                        "additionalProperties": false
                    },
                    "isError": { "type": "boolean" },
                    "_meta": { "type": "object" }
                },
                "required": ["content"],
                "additionalProperties": false
            })),
        });

        let (description, _) = build_exec_tool_description_and_definitions(
            &[
                ToolDefinition {
                    name: first_tool.name,
                    tool_name: first_tool.tool_name,
                    description: "First tool".to_string(),
                    kind: first_tool.kind,
                    input_schema: first_tool.input_schema,
                    pauses_cell_deadline: false,
                    signature: None,
                    input_schema_max_bytes: None,
                    output_schema: first_tool.output_schema,
                },
                ToolDefinition {
                    name: second_tool.name,
                    tool_name: second_tool.tool_name,
                    description: "Second tool".to_string(),
                    kind: second_tool.kind,
                    input_schema: second_tool.input_schema,
                    pauses_cell_deadline: false,
                    signature: None,
                    input_schema_max_bytes: None,
                    output_schema: second_tool.output_schema,
                },
            ],
            &[],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );

        assert_eq!(
            description
                .matches("type CallToolResult<TStructured = { [key: string]: unknown }>")
                .count(),
            1
        );
        assert_eq!(description.matches("Shared MCP Types:").count(), 1);
    }

    #[test]
    fn code_mode_only_description_renders_shared_mcp_types_for_deferred_tools() {
        let deferred_tool = ToolDefinition {
            name: "mcp__sample__alpha".to_string(),
            tool_name: ToolName::namespaced("mcp__sample__", "alpha"),
            description: "Deferred tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: Some(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            })),
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: Some(mcp_call_tool_result_schema(json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }))),
        };

        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &[deferred_tool],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );

        assert!(description.contains("Some deferred nested tools may be omitted"));
        assert!(description.contains("Shared MCP Types:"));
        assert!(!description.contains("### `mcp__sample__alpha`"));
    }

    #[test]
    fn exec_description_preserves_discovery_guidance_across_catalog_changes() {
        let deferred_tools = [ToolDefinition {
            name: "deferred_tool".to_string(),
            tool_name: ToolName::plain("deferred_tool"),
            description: "Deferred tool".to_string(),
            kind: CodeModeToolKind::Function,
            input_schema: None,
            pauses_cell_deadline: false,
            signature: None,
            input_schema_max_bytes: None,
            output_schema: None,
        }];
        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &deferred_tools,
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert!(description.contains("Some deferred nested tools may be omitted"));
        assert!(description.contains("### Deferred tools"));
        assert!(description.contains("- `tools.deferred_tool`: Deferred tool"));
        assert!(!description.contains("declare const tools: { deferred_tool"));
        let (empty_catalog_description, _) = build_exec_tool_description_and_definitions(
            &[],
            &[],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            /*messages*/ None,
        );
        assert!(!empty_catalog_description.contains("### Deferred tools"));
    }
}
