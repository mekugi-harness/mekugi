//! Built-in localhost Streamable HTTP MCP server exposing Mekugi Code Mode
//! (`exec`, `wait`, `fs`, `utils`, `ui`) backed directly by the sibling
//! `codex-code-mode-host` binary.
//!
//! Used by `mekugi connector --acp-agy` so ACP agents get Mekugi's full Code
//! Mode runtime and figure support without any external `mekugi-mcp` service.

mod async_user;
mod figures;
mod pty;
mod receipts;

use std::collections::HashMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context as _;
use axum::Router;
use axum::extract::Path as AxumPath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderName;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;
use axum::routing::post;
use codex_code_mode::CellId;
use codex_code_mode::CodeModeNestedToolCall;
use codex_code_mode::CodeModeSessionDelegate;
use codex_code_mode::CodeModeSessionProvider;
use codex_code_mode::CodeModeToolResult;
use codex_code_mode::DEFAULT_EXEC_YIELD_TIME_MS;
use codex_code_mode::DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL;
use codex_code_mode::DEFAULT_WAIT_YIELD_TIME_MS;
use codex_code_mode::ExecuteRequest;
use codex_code_mode::FunctionCallOutputContentItem;
use codex_code_mode::McpSession;
use codex_code_mode::NotificationFuture;
use codex_code_mode::ProcessOwnedGrpcCodeModeSessionProvider;
use codex_code_mode::RuntimeResponse;
use codex_code_mode::ToolCatalogFormat;
use codex_code_mode::ToolDefinition;
use codex_code_mode::ToolInvocationFuture;
use codex_code_mode::WaitRequest;
use codex_code_mode::execute_fs_op;
use codex_code_mode::parse_exec_source;
use codex_core::code_mode_mcp_contract;
use codex_tools::ToolSpec;
use codex_utils_image::MAX_SANITIZED_IMAGE_BYTES;
use codex_utils_image::PromptImageMode;
use codex_utils_image::load_for_prompt_bytes;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::code_mode_mcp::async_user::handle_schedule_wakeup;
use crate::code_mode_mcp::figures::load_figure;
use crate::code_mode_mcp::figures::save_figure;
use crate::code_mode_mcp::pty::PtyManager;
use crate::code_mode_mcp::receipts::ReceiptRecorder;
use crate::code_mode_mcp::receipts::load_receipt;
use crate::code_mode_mcp::receipts::record_exec_command;
use crate::code_mode_mcp::receipts::record_fs_op;
use crate::code_mode_mcp::receipts::record_view_image;
use crate::code_mode_mcp::receipts::save_receipt;
use crate::code_mode_mcp::receipts::snapshot_before_fs_op;
use crate::daemon_status::resolve_sibling_code_mode_host;

pub const CODE_MODE_MCP_TOKEN_ENV: &str = "MEKUGI_CODE_MODE_MCP_TOKEN";
const CODE_MODE_HOST_BIN_ENV: &str = "MEKUGI_CODE_MODE_HOST_BIN";
const HEADER_MCP_SESSION_ID: &str = "mcp-session-id";
const HEADER_MEKUGI_WORKDIR: &str = "x-mekugi-workdir";
const HEADER_MEKUGI_ACP_SESSION: &str = "x-mekugi-acp-session";
// Keep server-side exec/wait yield waits comfortably below typical 3m0s MCP client timeouts.
const MAX_YIELD_TIME_MS: u64 = 120_000;
const MAX_MCP_SESSIONS: usize = 64;
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Configuration for the built-in Code Mode MCP server.
#[derive(Debug, Clone)]
pub struct CodeModeMcpConfig {
    pub listen: String,
    pub figure_dir: PathBuf,
    pub default_workdir: PathBuf,
    pub token: Option<String>,
    pub host_program: Option<PathBuf>,
}

struct McpSessionState {
    workdir: tokio::sync::RwLock<PathBuf>,
    acp_session_id: Mutex<Option<String>>,
    code_mode: Mutex<Option<Arc<McpSession<McpSessionDelegate>>>>,
    pty: Arc<PtyManager>,
    next_wakeup_id: AtomicU64,
    last_used: Mutex<Instant>,
}

impl McpSessionState {
    fn new(workdir: PathBuf, acp_session_id: Option<String>) -> Self {
        Self {
            workdir: tokio::sync::RwLock::new(workdir),
            acp_session_id: Mutex::new(acp_session_id),
            code_mode: Mutex::new(None),
            pty: Arc::new(PtyManager::new()),
            next_wakeup_id: AtomicU64::new(1),
            last_used: Mutex::new(Instant::now()),
        }
    }

    async fn touch(&self) {
        *self.last_used.lock().await = Instant::now();
    }

    async fn shutdown(&self) {
        self.pty.shutdown_all().await;
        let cm = self.code_mode.lock().await.take();
        if let Some(cm) = cm {
            let _ = cm.shutdown().await;
        }
    }
}

struct ServerState {
    provider: Arc<dyn CodeModeSessionProvider>,
    figure_dir: PathBuf,
    default_workdir: PathBuf,
    token: Option<String>,
    mcp_tools_list: Value,
    nested_tools: Vec<ToolDefinition>,
    sessions: Mutex<HashMap<String, Arc<McpSessionState>>>,
}

struct McpSessionDelegate {
    workdir: PathBuf,
    pty: Arc<PtyManager>,
    recorder: ReceiptRecorder,
}

impl CodeModeSessionDelegate for McpSessionDelegate {
    fn invoke_tool<'a>(
        &'a self,
        invocation: CodeModeNestedToolCall,
        cancellation_token: CancellationToken,
    ) -> ToolInvocationFuture<'a> {
        let workdir = self.workdir.clone();
        let pty = Arc::clone(&self.pty);
        let recorder = &self.recorder;
        Box::pin(async move {
            let input = invocation.input.unwrap_or(Value::Null);
            if invocation.tool_name.namespace.as_deref() == Some("__mekugi_fs")
                && invocation.tool_name.name == "call"
            {
                let input_for_rec = input.clone();
                let (result, before) = tokio::task::spawn_blocking(move || {
                    let before = snapshot_before_fs_op(&input, &workdir);
                    let res = execute_fs_op(&input, &workdir);
                    (res, before)
                })
                .await
                .map_err(|err| format!("fs task panicked: {err}"))?;
                let result = result?;
                record_fs_op(recorder, &input_for_rec, &result, before);
                return Ok(CodeModeToolResult::Json(result));
            }
            match invocation.tool_name.name.as_str() {
                codex_code_mode::REQUEST_USER_INPUT_ASYNC_TOOL_NAME => {
                    let (body, questions) = codex_code_mode::async_questions(input)?;
                    let result =
                        json!({"ids": questions.iter().map(|q| &q.id).collect::<Vec<_>>()});
                    recorder.record_message(body, Some(questions))?;
                    Ok(CodeModeToolResult::Json(result))
                }
                codex_code_mode::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME => {
                    recorder.record_message(codex_code_mode::async_message(input)?, None)?;
                    Ok(CodeModeToolResult::Json(json!({"accepted": true})))
                }
                "exec_command" => {
                    let result = pty
                        .exec_command(&input, &workdir, cancellation_token)
                        .await?;
                    record_exec_command(recorder, &input, &result);
                    Ok(CodeModeToolResult::Json(result))
                }
                "write_stdin" => {
                    let result = pty.write_stdin(&input, cancellation_token).await?;
                    Ok(CodeModeToolResult::Json(result))
                }
                "wait_command" => {
                    let result = pty.wait_command(&input, cancellation_token).await?;
                    Ok(CodeModeToolResult::Json(result))
                }
                "view_image" => {
                    let input_for_rec = input.clone();
                    let result =
                        tokio::task::spawn_blocking(move || execute_view_image(&input, &workdir))
                            .await
                            .map_err(|err| format!("view_image task panicked: {err}"))??;
                    record_view_image(recorder, &input_for_rec);
                    Ok(CodeModeToolResult::Json(result))
                }
                other => Err(format!("unknown nested tool: {other}")),
            }
        })
    }

    fn notify<'a>(
        &'a self,
        _call_id: String,
        _cell_id: CellId,
        _text: String,
        _cancellation_token: CancellationToken,
    ) -> NotificationFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    fn cell_closed(&self, _cell_id: &CellId) {}
}

fn execute_view_image(input: &Value, workdir: &std::path::Path) -> Result<Value, String> {
    let raw_path = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "view_image requires non-empty string 'path'".to_string())?;
    let path = {
        let candidate = std::path::Path::new(raw_path);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            workdir.join(candidate)
        }
    };
    let meta = std::fs::metadata(&path)
        .map_err(|err| format!("failed to inspect image '{}': {err}", path.display()))?;
    if meta.len() as usize > MAX_SANITIZED_IMAGE_BYTES {
        return Err(format!(
            "image '{}' exceeds maximum size ({MAX_SANITIZED_IMAGE_BYTES} bytes)",
            path.display()
        ));
    }
    let bytes = std::fs::read(&path)
        .map_err(|err| format!("failed to read image '{}': {err}", path.display()))?;
    let encoded = load_for_prompt_bytes(&path, bytes, PromptImageMode::HIGH_DETAIL)
        .map_err(|err| format!("failed to decode image '{}': {err}", path.display()))?;
    Ok(json!({ "image_url": encoded.into_data_url() }))
}

fn tool_spec_to_mcp_json(spec: &ToolSpec) -> Value {
    let ToolSpec::Function(tool) = spec else {
        panic!("code_mode_mcp only converts function ToolSpec values");
    };
    let input_schema = serde_json::to_value(&tool.parameters)
        .unwrap_or_else(|_| json!({ "type": "object", "properties": {} }));
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": input_schema,
    })
}

fn nested_tool_definitions() -> Vec<ToolDefinition> {
    let specs = code_mode_mcp_contract::nested_code_mode_tool_specs();
    codex_tools::collect_code_mode_tool_definitions(
        specs.iter(),
        /*code_mode_input_schema_max_bytes*/ None,
        ToolCatalogFormat::Structured,
    )
}

fn resolve_host_program(explicit: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    if let Ok(env_path) = std::env::var(CODE_MODE_HOST_BIN_ENV)
        && !env_path.trim().is_empty()
    {
        return Ok(PathBuf::from(env_path));
    }
    let current_exe = std::env::current_exe().context("resolve current executable")?;
    resolve_sibling_code_mode_host(&current_exe).ok_or_else(|| {
        anyhow::anyhow!(
            "sibling codex-code-mode-host binary not found next to {}",
            current_exe.display()
        )
    })
}

fn build_router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post).delete(handle_mcp_delete))
        .route("/health", get(handle_health))
        .route("/figures/{id}", get(handle_figure_get))
        .route("/receipts/lookup", post(handle_receipt_lookup))
        .route("/processes", get(handle_processes_list))
        .route(
            "/processes/{mcp_session_id}/{process_id}/stop",
            post(handle_process_stop),
        )
        .with_state(state)
}

const MCP_EXEC_DESCRIPTION: &str = "Execute an async JavaScript module in Mekugi Code Mode (V8 isolate with text, image, ui, fs, utils, cd(path) to change thread cwd after success, and nested tools: exec_command, wait_command, write_stdin, view_image, request_user_input_async, send_message_to_user_async).";

fn create_server_state(
    provider: Arc<dyn CodeModeSessionProvider>,
    figure_dir: PathBuf,
    default_workdir: PathBuf,
    token: Option<String>,
) -> Arc<ServerState> {
    let nested_tools = nested_tool_definitions();
    let exec_mcp = json!({
        "name": codex_code_mode::PUBLIC_TOOL_NAME,
        "description": MCP_EXEC_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "Raw JavaScript module to execute in Mekugi Code Mode."
                },
                "workdir": {
                    "type": "string",
                    "description": "Optional working directory for fs and shell calls (defaults to session workspace)."
                },
                "yield_time_ms": {
                    "type": "integer",
                    "description": "Milliseconds to wait before yielding a running cell_id (default 10000, max 120000)."
                },
                "max_output_tokens": {
                    "type": "integer",
                    "description": "Maximum output token budget."
                }
            },
            "required": ["code"]
        }
    });
    let mcp_tools_list = json!({
        "tools": [
            exec_mcp,
            tool_spec_to_mcp_json(&code_mode_mcp_contract::wait_tool_spec()),
            tool_spec_to_mcp_json(&code_mode_mcp_contract::schedule_wakeup_tool_spec()),
        ]
    });
    Arc::new(ServerState {
        provider,
        figure_dir,
        default_workdir,
        token: token.filter(|t| !t.is_empty()),
        mcp_tools_list,
        nested_tools,
        sessions: Mutex::new(HashMap::new()),
    })
}

/// Runs the built-in Code Mode MCP server until stdin closes or a termination signal arrives.
#[tracing::instrument(skip_all)]
pub async fn run_code_mode_mcp(config: CodeModeMcpConfig) -> anyhow::Result<()> {
    let host_program = resolve_host_program(config.host_program)?;
    let provider: Arc<dyn CodeModeSessionProvider> = Arc::new(
        ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(host_program),
    );
    provider
        .availability()
        .map_err(|err| anyhow::anyhow!(err))?;

    std::fs::create_dir_all(&config.figure_dir)
        .with_context(|| format!("create figure dir {}", config.figure_dir.display()))?;

    let state = create_server_state(
        provider,
        config.figure_dir.clone(),
        config.default_workdir,
        config.token,
    );

    let listener = TcpListener::bind(&config.listen)
        .await
        .with_context(|| format!("bind code-mode MCP listener on {}", config.listen))?;
    let local_addr: SocketAddr = listener.local_addr()?;
    if !local_addr.ip().is_loopback() && state.token.is_none() {
        anyhow::bail!(
            "refusing to bind code-mode MCP on non-loopback address {local_addr} without {CODE_MODE_MCP_TOKEN_ENV}"
        );
    }
    let url = format!("http://{local_addr}/mcp");

    let ready = json!({
        "url": url,
        "figureDir": config.figure_dir.to_string_lossy(),
    });
    let mut ready_line = serde_json::to_string(&ready)?;
    ready_line.push('\n');
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(ready_line.as_bytes())?;
    stdout.flush()?;
    drop(stdout);

    let shutdown = CancellationToken::new();
    let shutdown_stdin = shutdown.clone();
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buf = [0_u8; 64];
        loop {
            match stdin.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    shutdown_stdin.cancel();
                    break;
                }
                Ok(_) => {}
            }
        }
    });
    let shutdown_sig = shutdown.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        shutdown_sig.cancel();
    });

    let app = build_router(Arc::clone(&state));
    let serve_res = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await;

    shutdown_all_sessions(&state).await;
    serve_res.context("serve code-mode MCP HTTP endpoint")
}

async fn shutdown_all_sessions(state: &ServerState) {
    let sessions: Vec<Arc<McpSessionState>> = state
        .sessions
        .lock()
        .await
        .drain()
        .map(|(_, s)| s)
        .collect();
    for session in sessions {
        session.shutdown().await;
    }
}

fn check_auth(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    let Some(raw) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(supplied) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(supplied.as_bytes(), expected.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn handle_health() -> impl IntoResponse {
    (StatusCode::OK, axum::Json(json!({ "status": "ok" })))
}

async fn handle_figure_get(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let figure_dir = state.figure_dir.clone();
    let loaded = tokio::task::spawn_blocking(move || load_figure(&figure_dir, &id))
        .await
        .ok()
        .flatten();
    match loaded {
        Some(raw) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            )],
            raw,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct ReceiptLookupRequest {
    code: String,
    output: String,
}

async fn handle_receipt_lookup(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<ReceiptLookupRequest>,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if req.code.is_empty() || req.output.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let figure_dir = state.figure_dir.clone();
    let loaded =
        tokio::task::spawn_blocking(move || load_receipt(&figure_dir, &req.code, &req.output))
            .await
            .ok()
            .flatten();
    match loaded {
        Some(raw) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            )],
            raw,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_processes_list(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let sessions: Vec<(String, Arc<McpSessionState>)> = state
        .sessions
        .lock()
        .await
        .iter()
        .map(|(sid, s)| (sid.clone(), Arc::clone(s)))
        .collect();
    let mut processes = Vec::new();
    for (mcp_session_id, session) in sessions {
        let acp_session_id = session.acp_session_id.lock().await.clone();
        for proc_info in session.pty.list_processes().await {
            processes.push(json!({
                "mcpSessionId": mcp_session_id,
                "acpSessionId": acp_session_id,
                "processId": proc_info.process_id,
                "command": proc_info.command,
                "workdir": proc_info.workdir,
            }));
        }
    }
    (
        StatusCode::OK,
        axum::Json(json!({ "processes": processes })),
    )
        .into_response()
}

async fn handle_process_stop(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath((mcp_session_id, process_id)): AxumPath<(String, String)>,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(pid) = process_id.parse::<u64>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let session = state.sessions.lock().await.get(&mcp_session_id).cloned();
    let Some(session) = session else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if session.pty.stop_process(pid).await {
        (StatusCode::OK, axum::Json(json!({ "stopped": true }))).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn handle_mcp_delete(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(sid) = header_string(&headers, HEADER_MCP_SESSION_ID) {
        let removed = state.sessions.lock().await.remove(&sid);
        if let Some(session) = removed {
            session.shutdown().await;
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

async fn handle_mcp_post(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let req: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return jsonrpc_response(
                None,
                jsonrpc_error(None, -32700, format!("parse error: {err}")),
            );
        }
    };

    // Notifications (no id) get 202 Accepted per MCP Streamable HTTP spec.
    if req.id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let id = req.id;

    let workdir_override = if let Some(encoded) = headers.get("x-mekugi-workdir-base64") {
        use base64::Engine;
        let Some(path) = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|path| !path.is_empty())
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        Some(PathBuf::from(path))
    } else {
        header_string(&headers, HEADER_MEKUGI_WORKDIR).map(PathBuf::from)
    };
    let acp_session_override = header_string(&headers, HEADER_MEKUGI_ACP_SESSION);
    let mut session_id = header_string(&headers, HEADER_MCP_SESSION_ID);

    match req.method.as_str() {
        "initialize" => {
            let new_sid = uuid::Uuid::now_v7().to_string();
            let workdir = workdir_override.unwrap_or_else(|| state.default_workdir.clone());
            insert_session_bounded(
                &state,
                new_sid.clone(),
                Arc::new(McpSessionState::new(workdir, acp_session_override)),
            )
            .await;
            let requested_version = req
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_VERSION);
            let payload = jsonrpc_result(
                id,
                json!({
                    "protocolVersion": requested_version,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "mekugi-code-mode",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            );
            jsonrpc_response(Some(new_sid), payload)
        }
        "ping" => jsonrpc_response(session_id, jsonrpc_result(id, json!({}))),
        "tools/list" => {
            jsonrpc_response(session_id, jsonrpc_result(id, state.mcp_tools_list.clone()))
        }
        "tools/call" => {
            let session = get_or_create_session(
                &state,
                &mut session_id,
                workdir_override.clone(),
                acp_session_override.clone(),
            )
            .await;
            let tool_name = req
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let call_res = match tool_name {
                "exec" => handle_exec_tool(&state, &session, &arguments).await,
                "wait" => handle_wait_tool(&state, &session, &arguments).await,
                "schedule_wakeup" => handle_schedule_wakeup(&arguments, &session.next_wakeup_id)
                    .map(|(text, is_error)| {
                        (vec![json!({ "type": "text", "text": text })], is_error)
                    }),
                other => Err(format!("unknown tool: {other}")),
            };

            let payload = match call_res {
                Ok((content, is_error)) => jsonrpc_result(
                    id,
                    json!({
                        "content": content,
                        "isError": is_error,
                    }),
                ),
                Err(msg) => jsonrpc_result(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": msg }],
                        "isError": true,
                    }),
                ),
            };
            jsonrpc_response(session_id, payload)
        }
        other => jsonrpc_response(
            session_id,
            jsonrpc_error(id, -32601, format!("method not found: {other}")),
        ),
    }
}

async fn insert_session_bounded(state: &ServerState, sid: String, session: Arc<McpSessionState>) {
    let evicted = {
        let mut guard = state.sessions.lock().await;
        let mut evicted_session = None;
        if guard.len() >= MAX_MCP_SESSIONS && !guard.contains_key(&sid) {
            // Find the least recently used session without holding its mutex across awaits.
            let mut oldest: Option<(String, Instant)> = None;
            for (k, v) in guard.iter() {
                if let Ok(ts) = v.last_used.try_lock() {
                    let t = *ts;
                    if oldest.as_ref().is_none_or(|(_, prev)| t < *prev) {
                        oldest = Some((k.clone(), t));
                    }
                }
            }
            if let Some((old_key, _)) = oldest {
                evicted_session = guard.remove(&old_key);
            }
        }
        guard.insert(sid, session);
        evicted_session
    };
    if let Some(old) = evicted {
        old.shutdown().await;
    }
}

async fn get_or_create_session(
    state: &ServerState,
    session_id: &mut Option<String>,
    workdir_override: Option<PathBuf>,
    acp_session_override: Option<String>,
) -> Arc<McpSessionState> {
    if let Some(sid) = session_id.as_ref() {
        let existing = state.sessions.lock().await.get(sid).cloned();
        if let Some(session) = existing {
            if let Some(acp_sid) = acp_session_override {
                *session.acp_session_id.lock().await = Some(acp_sid);
            }
            session.touch().await;
            return session;
        }
    }
    let sid = session_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    *session_id = Some(sid.clone());
    let workdir = workdir_override.unwrap_or_else(|| state.default_workdir.clone());
    let created = Arc::new(McpSessionState::new(workdir, acp_session_override));
    insert_session_bounded(state, sid, Arc::clone(&created)).await;
    created
}

async fn reset_broken_code_mode_session(
    session: &McpSessionState,
    failed: &Arc<McpSession<McpSessionDelegate>>,
) {
    let removed = {
        let mut guard = session.code_mode.lock().await;
        if guard
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, failed))
        {
            guard.take()
        } else {
            None
        }
    };
    if let Some(broken) = removed {
        let _ = broken.shutdown().await;
    }
}

async fn ensure_code_mode_session(
    state: &ServerState,
    session: &McpSessionState,
) -> Result<Arc<McpSession<McpSessionDelegate>>, String> {
    {
        let guard = session.code_mode.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }
    }
    let created = Arc::new(McpSession::open(state.provider.as_ref()).await?);
    let extra = {
        let mut guard = session.code_mode.lock().await;
        if let Some(existing) = guard.as_ref() {
            (Arc::clone(existing), Some(created))
        } else {
            *guard = Some(Arc::clone(&created));
            (created, None)
        }
    };
    if let Some(duplicate) = extra.1 {
        let _ = duplicate.shutdown().await;
    }
    Ok(extra.0)
}

async fn handle_exec_tool(
    state: &ServerState,
    session: &McpSessionState,
    args: &Value,
) -> Result<(Vec<Value>, bool), String> {
    let raw_code = args
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| "exec requires string 'code' argument".to_string())?;
    let parsed = parse_exec_source(raw_code)?;
    let arg_yield = args.get("yield_time_ms").and_then(Value::as_u64);
    let arg_max_tokens = args
        .get("max_output_tokens")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok());

    let yield_time_ms = parsed
        .yield_time_ms
        .or(arg_yield)
        .unwrap_or(DEFAULT_EXEC_YIELD_TIME_MS)
        .min(MAX_YIELD_TIME_MS);
    let max_output_tokens = parsed
        .max_output_tokens
        .or(arg_max_tokens)
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL);

    let session_workdir = session.workdir.read().await;
    let cell_workdir = match args.get("workdir").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                session_workdir.join(p)
            }
        }
        _ => session_workdir.clone(),
    };

    let cm_session = ensure_code_mode_session(state, session).await?;
    let delegate = Arc::new(McpSessionDelegate {
        workdir: cell_workdir,
        pty: Arc::clone(&session.pty),
        recorder: ReceiptRecorder::new(),
    });

    let started = Instant::now();
    let request = ExecuteRequest {
        tool_call_id: format!("call-{}", uuid::Uuid::now_v7().simple()),
        enabled_tools: state.nested_tools.clone(),
        source: parsed.code,
        yield_time_ms: Some(yield_time_ms),
        max_output_tokens: Some(max_output_tokens),
    };

    let response = match cm_session.execute(request, delegate.clone()).await {
        Ok(resp) => resp,
        Err(err) => {
            reset_broken_code_mode_session(session, &cm_session).await;
            return Err(err);
        }
    };
    let elapsed = started.elapsed();
    Ok(format_runtime_response(
        &state.figure_dir,
        session,
        &cm_session,
        session_workdir,
        response,
        elapsed,
        Some((raw_code, &delegate.workdir, &delegate.recorder)),
    )
    .await)
}

async fn handle_wait_tool(
    state: &ServerState,
    session: &McpSessionState,
    args: &Value,
) -> Result<(Vec<Value>, bool), String> {
    let cell_id = args
        .get("cell_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "wait requires string 'cell_id' argument".to_string())?;
    let terminate = args
        .get("terminate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let yield_time_ms = args
        .get("yield_time_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_WAIT_YIELD_TIME_MS)
        .min(MAX_YIELD_TIME_MS);
    let max_output_tokens = args
        .get("max_tokens")
        .or_else(|| args.get("max_output_tokens"))
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok());

    let cm_session = ensure_code_mode_session(state, session).await?;
    let started = Instant::now();
    let session_workdir = session.workdir.read().await;
    let request = WaitRequest {
        cell_id: CellId::new(cell_id.to_string()),
        yield_time_ms,
        max_output_tokens,
    };
    let (outcome, delegate) = match cm_session.observe(request, terminate).await {
        Ok(outcome) => outcome,
        Err(err) => {
            reset_broken_code_mode_session(session, &cm_session).await;
            return Err(err);
        }
    };
    let elapsed = started.elapsed();
    let response = RuntimeResponse::from(outcome);
    let wait_key = format!("wait:{cell_id}");
    let receipt = delegate
        .as_ref()
        .map(|d| (wait_key.as_str(), d.workdir.as_path(), &d.recorder));
    Ok(format_runtime_response(
        &state.figure_dir,
        session,
        &cm_session,
        session_workdir,
        response,
        elapsed,
        receipt,
    )
    .await)
}

fn parse_data_url_image(image_url: &str) -> Option<(&str, &str)> {
    let rest = image_url.strip_prefix("data:")?;
    let (header, data) = rest.split_once(',')?;
    let mime = header.strip_suffix(";base64")?;
    if mime.is_empty() || data.is_empty() {
        return None;
    }
    Some((mime, data))
}

#[tracing::instrument(skip_all)]
async fn prepare_cd<'a>(
    session: &'a McpSessionState,
    cm: &McpSession<McpSessionDelegate>,
    workdir: tokio::sync::RwLockReadGuard<'_, PathBuf>,
    base: PathBuf,
    path: String,
) -> Result<Option<(tokio::sync::RwLockWriteGuard<'a, PathBuf>, PathBuf)>, String> {
    let next =
        tokio::task::spawn_blocking(move || code_mode_mcp_contract::resolve_cd(&base, &path))
            .await
            .map_err(|err| err.to_string())??;
    if next == *workdir {
        return Ok(None);
    }
    if cm.active_count() != 0 || !session.pty.list_processes().await.is_empty() {
        return Err("cd requires idle shells and other cells".into());
    }
    let previous = workdir.clone();
    drop(workdir);
    let guard = session
        .workdir
        .try_write()
        .map_err(|_| "cd requires idle cells")?;
    if *guard != previous {
        return Err("cwd changed during cd".into());
    }
    Ok(Some((guard, next)))
}

#[tracing::instrument(skip_all)]
async fn format_runtime_response(
    figure_dir: &std::path::Path,
    session: &McpSessionState,
    cm: &McpSession<McpSessionDelegate>,
    workdir: tokio::sync::RwLockReadGuard<'_, PathBuf>,
    response: RuntimeResponse,
    elapsed: Duration,
    receipt_ctx: Option<(&str, &std::path::Path, &ReceiptRecorder)>,
) -> (Vec<Value>, bool) {
    // Refusal is part of the completed cell's output, not a transport error.
    let pending = match &response {
        RuntimeResponse::Result {
            requested_cwd: Some(path),
            error_text: None,
            ..
        } => match receipt_ctx {
            Some((_, base, _)) => {
                prepare_cd(session, cm, workdir, base.to_owned(), path.clone()).await
            }
            None => Err("missing cell context".to_string()),
        },
        _ => Ok(None),
    };
    let wall_secs = elapsed.as_secs_f64();
    let (header, items, mut failed, script_error) = match response {
        RuntimeResponse::Yielded {
            cell_id,
            content_items,
            ..
        } => (
            format!("Wall time: {wall_secs:.4} seconds\nScript running with cell ID {cell_id}"),
            content_items,
            false,
            None,
        ),
        RuntimeResponse::Terminated {
            cell_id,
            content_items,
            ..
        } => (
            format!("Wall time: {wall_secs:.4} seconds\nScript terminated (cell ID {cell_id})"),
            content_items,
            false,
            None,
        ),
        RuntimeResponse::Result {
            content_items,
            error_text,
            ..
        } => match error_text {
            Some(err) => (
                format!("Wall time: {wall_secs:.4} seconds\nScript failed:\n{err}"),
                content_items,
                true,
                Some(err),
            ),
            None => (
                format!("Wall time: {wall_secs:.4} seconds\nScript completed"),
                content_items,
                false,
                None,
            ),
        },
    };

    let mut text_parts: Vec<String> = Vec::new();
    let mut figure_jsons: Vec<String> = Vec::new();
    let mut image_blocks: Vec<Value> = Vec::new();

    for item in items {
        match item {
            FunctionCallOutputContentItem::InputText { text } => {
                if !text.is_empty() {
                    text_parts.push(text);
                }
            }
            FunctionCallOutputContentItem::InputFigure { json } => {
                figure_jsons.push(json);
            }
            FunctionCallOutputContentItem::InputImage { image_url, .. } => {
                if let Some((mime, data)) = parse_data_url_image(&image_url) {
                    image_blocks.push(json!({
                        "type": "image",
                        "data": data,
                        "mimeType": mime,
                    }));
                } else {
                    text_parts.push("[image emitted]".to_string());
                }
            }
            FunctionCallOutputContentItem::InputAudio { .. } => {
                text_parts.push("[audio emitted]".to_string());
            }
        }
    }

    let mut figure_lines: Vec<String> = Vec::new();
    if !figure_jsons.is_empty() {
        let dir = figure_dir.to_path_buf();
        let saved = tokio::task::spawn_blocking(move || {
            figure_jsons
                .into_iter()
                .map(|raw| save_figure(&dir, &raw).map(|fig| (fig, raw)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();

        for result in saved {
            match result {
                Ok((fig, raw_json)) => {
                    if let Some((_, _, recorder)) = receipt_ctx {
                        recorder.record_figure(fig.id.clone(), raw_json);
                    }
                    figure_lines.push(fig.receipt_line());
                }
                Err(err) => tracing::warn!("failed to persist code-mode figure: {err}"),
            }
        }
    }

    let mut out = header;
    let body = text_parts.join("\n");
    if !body.is_empty() || !figure_lines.is_empty() {
        out.push_str("\nOutput:\n");
        if !body.is_empty() {
            out.push_str(&body);
            if !figure_lines.is_empty() {
                out.push('\n');
            }
        }
        if !figure_lines.is_empty() {
            out.push_str(&figure_lines.join("\n"));
        }
    }
    let mut change = pending.unwrap_or_else(|error| {
        out.push_str(&format!("\ncd: {error}"));
        failed = true;
        None
    });
    if let Some((raw_code, cell_workdir, recorder)) = receipt_ctx {
        let before_cd = out.len();
        let mut receipt_items = recorder.build_items(cell_workdir, script_error.as_deref());
        if let Some((from, to)) = &change {
            use codex_utils_path_uri::LegacyAppPathString;
            out.push_str(&format!("\ncwd: {}", to.display()));
            receipt_items.push(
                codex_app_server_protocol::ThreadItemPayload::ProjectSwitch {
                    id: uuid::Uuid::now_v7().to_string(),
                    from: LegacyAppPathString::from_path(from),
                    to: LegacyAppPathString::from_path(to),
                },
            );
        }
        if !receipt_items.is_empty() {
            let dir = figure_dir.to_path_buf();
            // Identical scripts or wait IDs and rounded timings can carry different events.
            let messaging = receipt_items.iter().any(|item| {
                matches!(
                    item,
                    codex_app_server_protocol::ThreadItemPayload::AgentMessage { .. }
                )
            });
            let receipt_start = out.len();
            out.push_str(&format!("\nReceipt: {}", uuid::Uuid::now_v7().simple()));
            let code_owned = raw_code.to_string();
            let out_owned = out.clone();
            let save_res = tokio::task::spawn_blocking(move || {
                save_receipt(&dir, &code_owned, &out_owned, receipt_items)
            })
            .await;
            if let Err(err) = save_res.map_err(|e| e.to_string()).and_then(|r| r) {
                out.truncate(receipt_start);
                tracing::warn!("failed to persist code-mode receipt: {err}");
                if change.take().is_some() {
                    out.truncate(before_cd);
                    out.push_str(&format!("\ncd receipt delivery failed: {err}"));
                    failed = true;
                } else if messaging {
                    out.push_str(&format!("\nReceipt delivery failed: {err}"));
                    failed = true;
                }
            }
        }
    }
    let mut content = Vec::with_capacity(1 + image_blocks.len());
    content.push(json!({ "type": "text", "text": out }));
    content.extend(image_blocks);
    if let Some((mut guard, next)) = change {
        *guard = next;
    }
    (content, failed)
}

fn jsonrpc_result(id: Option<Value>, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result,
    })
}

fn jsonrpc_error(id: Option<Value>, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn jsonrpc_response(session_id: Option<String>, payload: Value) -> Response {
    let mut response = (StatusCode::OK, axum::Json(payload)).into_response();
    if let Some(sid) = session_id
        && let Ok(val) = HeaderValue::from_str(&sid)
    {
        response
            .headers_mut()
            .insert(HeaderName::from_static(HEADER_MCP_SESSION_ID), val);
    }
    response
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
