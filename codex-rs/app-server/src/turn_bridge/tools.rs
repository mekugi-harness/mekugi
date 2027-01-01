//! Public tool contracts and their conversion to native turn calls.
//! The gateway publishes these schemas, not a separate Python catalog.

use codex_code_mode::DEFAULT_EXEC_YIELD_TIME_MS;
use codex_code_mode::DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL;
use codex_code_mode::DEFAULT_WAIT_YIELD_TIME_MS;
use codex_code_mode::PUBLIC_TOOL_NAME;
use codex_code_mode::ToolCatalogFormat;
use codex_code_mode::WAIT_TOOL_NAME;
use codex_code_mode::devbox::Call;
use codex_code_mode::devbox::Request;
use codex_code_mode::parse_exec_source_with_receipt;
use codex_core::code_mode_mcp_contract::native_shell_tool_specs;
use codex_tools::ToolSpec;
use codex_tools::code_mode_mcp_contract as contract;
use codex_tools::collect_code_mode_tool_definitions;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use uuid::Uuid;

use super::Bridge;

// Leave room for dispatch, model sampling, serialization and the tailnet.
const MAX_YIELD_MS: u64 = 20_000;
const INVALID_TICKET: &str = "Requires a live Mekugi turn with workspace context enabled.";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Exec {
    /// Raw JavaScript with the current turn's receipt pragma on line one.
    code: String,
    /// Milliseconds before yielding (default 10000, capped at 20000).
    yield_time_ms: Option<u64>,
    /// Output token budget (default 10000).
    #[schemars(range(min = 100, max = 100000))]
    max_output_tokens: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Wait {
    /// The current Mekugi turn's ticket, copied verbatim.
    ticket: String,
    /// Full cell ID from the most recent yield, not a shell session ID.
    cell_id: String,
    /// Milliseconds before yielding (default 10000, capped at 20000).
    yield_time_ms: Option<u64>,
    /// Output token budget (default 10000).
    #[schemars(range(min = 100, max = 100000))]
    max_output_tokens: Option<usize>,
    /// Stop the cell instead of waiting.
    #[serde(default)]
    terminate: bool,
}

#[derive(Deserialize)]
struct Wakeup {
    ticket: String,
    #[serde(flatten)]
    args: Value,
}

fn ticket(value: &str) -> Result<Uuid, &'static str> {
    Uuid::try_parse(value)
        .ok()
        .filter(|ticket| ticket.simple().to_string() == value && !ticket.is_nil())
        .ok_or(INVALID_TICKET)
}

fn budget(tokens: Option<usize>) -> Result<usize, &'static str> {
    let n = tokens.unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL);
    if !(100..=100_000).contains(&n) {
        return Err("Expected max_output_tokens between 100 and 100000.");
    }
    Ok(n)
}

pub(super) fn parse(
    bridge: &Bridge,
    path: &str,
    request: Request,
    body: &[u8],
) -> Result<(Uuid, Call), &'static str> {
    match path {
        "/exec" => {
            let args: Exec = serde_json::from_slice(body).map_err(|_| "Invalid exec arguments.")?;
            let (mut source, receipt) = parse_exec_source_with_receipt(&args.code)
                .map_err(|_| "Invalid JavaScript source or first-line receipt pragma.")?;
            let ticket = ticket(receipt.as_deref().ok_or(INVALID_TICKET)?)?;
            source.yield_time_ms = Some(
                source
                    .yield_time_ms
                    .or(args.yield_time_ms)
                    .unwrap_or(DEFAULT_EXEC_YIELD_TIME_MS)
                    .min(MAX_YIELD_MS),
            );
            source.max_output_tokens =
                Some(budget(source.max_output_tokens.or(args.max_output_tokens))?);
            Ok((
                ticket,
                Call::Exec {
                    request,
                    input: source.into_tool_input(),
                },
            ))
        }
        "/wait" => {
            let args: Wait = serde_json::from_slice(body).map_err(|_| "Invalid wait arguments.")?;
            let ticket = ticket(&args.ticket)?;
            let cell_id = bridge
                .open_cell(ticket, &args.cell_id)
                .ok_or("Expected a cell yielded by this turn.")?;
            Ok((
                ticket,
                Call::Wait {
                    request,
                    cell_id,
                    yield_time_ms: args
                        .yield_time_ms
                        .unwrap_or(DEFAULT_WAIT_YIELD_TIME_MS)
                        .min(MAX_YIELD_MS),
                    max_tokens: Some(budget(args.max_output_tokens)?),
                    terminate: args.terminate,
                },
            ))
        }
        "/schedule_wakeup" => {
            let args: Wakeup =
                serde_json::from_slice(body).map_err(|_| "Invalid wake-up arguments.")?;
            let ticket = ticket(&args.ticket)?;
            let (at, reason) = contract::validate_schedule_wakeup_args(args.args).map_err(
                |_| "Expected a future 'at' or a positive 'after' and an optional reason.",
            )?;
            Ok((
                ticket,
                Call::ScheduleWakeup {
                    request,
                    at: at.to_rfc3339(),
                    reason,
                },
            ))
        }
        _ => Err("Unknown turn action."),
    }
}

pub(super) const GEMINI_EXEC_GUIDANCE: &str = r#"Gemini returns text. Never dump raw base64 via text(). [figure: ui] is already displayed.
Read and follow applicable instructions and the guides they reference before acting.
Use `await tools.send_message_to_user_async("…")` to speak mid-turn. If the user asks a question or redirects you, answer or acknowledge the change immediately before continuing. For substantial work, say what you're checking early and report meaningful findings, changes of plan or blockers.
Use `tools.request_user_input_async` only when you need the user's input.
Before finishing, ask yourself: if the user said "keep going", what in-scope work or verification remains? Do it now. Wait for checks, inspect results, fix failures within scope and recheck. Report anything you couldn't verify.
If authorized work remains unfinished when stopping (not waiting on the user), end with [mekugi:continue] on its own line to continue."#;

pub(super) fn specs() -> Value {
    // A static connection must not reveal per-project MCP configuration.
    // The native turn supplies its effective catalog lazily via ALL_TOOLS.
    let [exec_command, wait_command] = native_shell_tool_specs();
    let nested = [
        exec_command,
        wait_command,
        contract::default_request_user_input_async_tool_spec(),
        contract::send_message_to_user_async_tool_spec(),
        contract::title_tool_spec(),
    ];
    let definitions =
        collect_code_mode_tool_definitions(&nested, None, ToolCatalogFormat::Structured);
    let exec = contract::build_mcp_exec_tool_description(&definitions, DEFAULT_EXEC_YIELD_TIME_MS);
    let ToolSpec::Function(wait) = contract::wait_tool_spec() else {
        unreachable!()
    };
    let ToolSpec::Function(wakeup) = contract::schedule_wakeup_tool_spec() else {
        unreachable!()
    };
    let mut alarm = json!(wakeup.parameters);
    let wait_schema = contract::schema::<Wait>();
    alarm["properties"]["ticket"] = wait_schema["properties"]["ticket"].clone();
    alarm["required"] = json!(["ticket"]);
    json!({"tools":[
        {
            "name": PUBLIC_TOOL_NAME,
            "description": format!(
                "Run shell commands, edit files, inspect git repos, build, test and deploy in the active Mekugi turn.\n{exec}\n{GEMINI_EXEC_GUIDANCE}"
            ),
            "inputSchema": contract::schema::<Exec>(),
        },
        {
            "name": WAIT_TOOL_NAME,
            "description": format!("Resume a shell, build, test or other running JavaScript cell.\n{}", wait.description),
            "inputSchema": wait_schema,
        },
        {
            "name": wakeup.name,
            "description": wakeup.description,
            "inputSchema": alarm,
        },
    ]})
}
