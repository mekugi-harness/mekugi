//! Public tool contracts and their conversion to native turn calls.
//! The gateway publishes these schemas, not a separate Python catalog.

use codex_code_mode::DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL;
use codex_code_mode::PUBLIC_TOOL_NAME;
use codex_code_mode::WAIT_TOOL_NAME;
use codex_code_mode::devbox::Call;
use codex_code_mode::devbox::Request;
use codex_code_mode::parse_exec_source_with_receipt;
use codex_core::gemini::DEVBOX_EXEC_MCP_DESCRIPTION;
use codex_core::gemini::DEVBOX_MAX_YIELD_MS;
use codex_core::gemini::DEVBOX_WAIT_MCP_DESCRIPTION;
use codex_tools::code_mode_mcp_contract as contract;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use uuid::Uuid;

use super::Bridge;

const MISSING_EXEC_RECEIPT: &str = "Missing or invalid first-line // @exec: {\"receipt\":\"...\"} pragma; copy the current turn's receipt from <codex_internal_context source=\"devbox\">.";
const INVALID_WAIT_TICKET: &str = "Invalid wait ticket; copy the current turn's ticket verbatim from <codex_internal_context source=\"devbox\">.";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Exec {
    /// Raw JavaScript with the current turn's receipt pragma on line one.
    code: String,
    /// Milliseconds before yielding (default 20000, capped at 20000).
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
    /// Milliseconds before yielding (default 20000, capped at 20000).
    yield_time_ms: Option<u64>,
    /// Output token budget (default 10000).
    #[schemars(range(min = 100, max = 100000))]
    max_output_tokens: Option<usize>,
    /// Stop the cell instead of waiting.
    #[serde(default)]
    terminate: bool,
}

fn ticket(value: &str, err: &'static str) -> Result<Uuid, &'static str> {
    Uuid::try_parse(value)
        .ok()
        .filter(|ticket| ticket.simple().to_string() == value && !ticket.is_nil())
        .ok_or(err)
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
            let ticket = ticket(
                receipt.as_deref().ok_or(MISSING_EXEC_RECEIPT)?,
                MISSING_EXEC_RECEIPT,
            )?;
            source.yield_time_ms = Some(
                source
                    .yield_time_ms
                    .or(args.yield_time_ms)
                    .unwrap_or(DEVBOX_MAX_YIELD_MS)
                    .min(DEVBOX_MAX_YIELD_MS),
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
            let ticket = ticket(&args.ticket, INVALID_WAIT_TICKET)?;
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
                        .unwrap_or(DEVBOX_MAX_YIELD_MS)
                        .min(DEVBOX_MAX_YIELD_MS),
                    max_tokens: Some(budget(args.max_output_tokens)?),
                    terminate: args.terminate,
                },
            ))
        }
        _ => Err("Unknown turn action."),
    }
}

pub(super) fn specs() -> Value {
    // Keep MCP tool descriptions thin: external clients defer MCP declarations,
    // so Code Mode instructions, nested tool signatures, and shell helpers are
    // delivered in the first request instead.
    json!({"tools":[
        {
            "name": PUBLIC_TOOL_NAME,
            "description": DEVBOX_EXEC_MCP_DESCRIPTION,
            "inputSchema": contract::schema::<Exec>(),
        },
        {
            "name": WAIT_TOOL_NAME,
            "description": DEVBOX_WAIT_MCP_DESCRIPTION,
            "inputSchema": contract::schema::<Wait>(),
        },
    ]})
}
