//! Built-in localhost Streamable HTTP MCP server exposing Mekugi Code Mode
//! (`exec`, `wait`, `fs`, `utils`, `ui`) backed directly by the sibling
//! `codex-code-mode-host` binary.
//!
//! Used by `mekugi connector --acp-agy` so ACP agents get Mekugi's full Code
//! Mode runtime and figure support without any external `mekugi-mcp` service.

mod receipts;

use std::collections::HashMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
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
use codex_code_mode::ExecPlan;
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

use crate::code_mode_mcp::receipts::ReceiptRecorder;
use crate::code_mode_mcp::receipts::load_receipt;
use crate::code_mode_mcp::receipts::receipt_key;
use crate::code_mode_mcp::receipts::record_exec_command;
use crate::code_mode_mcp::receipts::record_fs_op;
use crate::code_mode_mcp::receipts::record_view_image;
use crate::code_mode_mcp::receipts::save_receipt;
use crate::code_mode_mcp::receipts::snapshot_before_fs_op;
use crate::daemon_status::resolve_sibling_code_mode_host;
use codex_core::code_mode_mcp_contract::McpShell;

pub const CODE_MODE_MCP_TOKEN_ENV: &str = "MEKUGI_CODE_MODE_MCP_TOKEN";
const CODE_MODE_HOST_BIN_ENV: &str = "MEKUGI_CODE_MODE_HOST_BIN";
const HEADER_MCP_SESSION_ID: &str = "mcp-session-id";
const HEADER_MEKUGI_WORKDIR: &str = "x-mekugi-workdir";
const HEADER_MEKUGI_ACP_SESSION: &str = "x-mekugi-acp-session";
// Keep default server-side exec/wait yield waits comfortably below typical 3m0s MCP client timeouts.
const MAX_YIELD_TIME_MS: u64 = 120_000;
const MAX_CONFIGURABLE_YIELD_TIME_MS: u64 = 300_000;
const MAX_MCP_SESSIONS: usize = 64;
const MAX_RECEIPT_SESSIONS: usize = 4096;
const SSE_CHANNEL_CAPACITY: usize = 16;
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

fn resolve_max_yield_time_ms(configured: Option<u64>) -> u64 {
    configured
        .filter(|&ms| ms > 0)
        .unwrap_or(MAX_YIELD_TIME_MS)
        .min(MAX_CONFIGURABLE_YIELD_TIME_MS)
}

/// Configuration for the built-in Code Mode MCP server.
#[derive(Debug, Clone)]
pub struct CodeModeMcpConfig {
    pub listen: String,
    pub figure_dir: PathBuf,
    pub default_workdir: PathBuf,
    pub token: Option<String>,
    pub host_program: Option<PathBuf>,
    pub max_yield_time_ms: Option<u64>,
}

struct McpSessionState {
    workdir: tokio::sync::RwLock<PathBuf>,
    workdir_locked: AtomicBool,
    acp_session_id: Mutex<Option<String>>,
    code_mode: Mutex<Option<Arc<McpSession<McpSessionDelegate>>>>,
    shell: Arc<McpShell>,
    sse_tx: Mutex<Option<tokio::sync::mpsc::Sender<String>>>,
    next_server_req_id: AtomicU64,
    last_used: Mutex<Instant>,
}

impl McpSessionState {
    fn new(
        workdir: PathBuf,
        workdir_locked: bool,
        acp_session_id: Option<String>,
        foreground_wait: Duration,
    ) -> Self {
        Self {
            workdir: tokio::sync::RwLock::new(workdir),
            workdir_locked: AtomicBool::new(workdir_locked),
            acp_session_id: Mutex::new(acp_session_id),
            code_mode: Mutex::new(None),
            shell: Arc::new(McpShell::new(foreground_wait)),
            sse_tx: Mutex::new(None),
            next_server_req_id: AtomicU64::new(1),
            last_used: Mutex::new(Instant::now()),
        }
    }

    async fn touch(&self) {
        *self.last_used.lock().await = Instant::now();
    }

    async fn enqueue_roots_list(&self) {
        if self.workdir_locked.load(Ordering::Relaxed) {
            return;
        }
        let tx = self.sse_tx.lock().await.clone();
        let Some(tx) = tx else {
            return;
        };
        let req_id = self.next_server_req_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": format!("roots-{req_id}"),
            "method": "roots/list",
            "params": {},
        })
        .to_string();
        let _ = tx.try_send(payload);
    }

    async fn shutdown(&self) {
        let _ = self.sse_tx.lock().await.take();
        self.shell.shutdown_all().await;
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
    max_yield_time_ms: u64,
    mcp_tools_list: Value,
    nested_tools: Vec<ToolDefinition>,
    sessions: Mutex<HashMap<String, Arc<McpSessionState>>>,
    receipt_sessions: Mutex<HashMap<String, String>>,
}

struct McpSessionDelegate {
    workdir: PathBuf,
    shell: Arc<McpShell>,
    recorder: ReceiptRecorder,
}

impl CodeModeSessionDelegate for McpSessionDelegate {
    fn invoke_tool<'a>(
        &'a self,
        invocation: CodeModeNestedToolCall,
        cancellation_token: CancellationToken,
    ) -> ToolInvocationFuture<'a> {
        let workdir = self.workdir.clone();
        let shell = Arc::clone(&self.shell);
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
                    let result = shell
                        .exec_command(invocation.cell_id, &input, &workdir, cancellation_token)
                        .await?;
                    record_exec_command(recorder, &input, &result);
                    Ok(CodeModeToolResult::Json(result))
                }
                "wait_for" => {
                    let result = shell
                        .wait_for(&invocation.cell_id, &input, cancellation_token)
                        .await?;
                    if let Some(id) = result["id"].as_str() {
                        recorder.record_reminder(
                            id,
                            json!({
                                "id": id, "at": result["at"], "reason": input["reason"],
                            })
                            .to_string(),
                        )?;
                    }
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

pub async fn acp_environment_context(cwd: &std::path::Path) -> std::io::Result<String> {
    codex_core::context::render_acp_environment_context(
        cwd,
        &codex_shell_command::shell_detect::default_user_shell()
            .shell_path
            .to_string_lossy(),
    )
    .await
}

fn nested_tool_definitions(shell_guidance: &str) -> Vec<ToolDefinition> {
    let mut specs = vec![
        codex_tools::code_mode_mcp_contract::default_request_user_input_async_tool_spec(),
        codex_tools::code_mode_mcp_contract::send_message_to_user_async_tool_spec(),
        code_mode_mcp_contract::view_image_tool_spec(),
    ];
    let shell = code_mode_mcp_contract::mcp_shell_tool_specs(shell_guidance);
    let mut pauses = vec![codex_code_mode::REQUEST_USER_INPUT_ASYNC_TOOL_NAME.to_owned()];
    for (spec, pause) in shell {
        if pause {
            pauses.push(spec.name().to_owned());
        }
        specs.push(spec);
    }
    let mut defs = codex_tools::collect_code_mode_tool_definitions(
        &specs,
        /*code_mode_input_schema_max_bytes*/ None,
        ToolCatalogFormat::Structured,
    );
    for def in &mut defs {
        def.pauses_cell_deadline = pauses.contains(&def.name);
    }
    defs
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
        .route(
            "/mcp",
            get(handle_mcp_get)
                .post(handle_mcp_post)
                .delete(handle_mcp_delete),
        )
        .route("/health", get(handle_health))
        .route("/receipts/lookup", post(handle_receipt_lookup))
        .route(
            "/sessions/{mcp_session_id}/owner",
            post(handle_session_owner),
        )
        .route("/processes", get(handle_processes_list))
        .route(
            "/processes/{mcp_session_id}/{process_id}/stop",
            post(handle_process_stop),
        )
        .with_state(state)
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ExecArgs<'a> {
    /// Raw JavaScript module to execute.
    code: &'a str,
    /// Working directory for fs and shell calls. Defaults to the session workspace.
    workdir: Option<String>,
    /// Milliseconds before yielding a running cell ID.
    yield_time_ms: Option<u64>,
    /// Maximum output token budget.
    max_output_tokens: Option<usize>,
}

/// The bundled agy launcher requests the maximum yield window. Its static
/// profile supplies portable shell guidance separately from host discovery.
pub fn agy_code_mode_mcp_catalog() -> (Vec<Value>, Vec<ToolDefinition>) {
    code_mode_mcp_catalog("", MAX_CONFIGURABLE_YIELD_TIME_MS)
}

fn code_mode_mcp_catalog(
    shell_guidance: &str,
    max_yield_time_ms: u64,
) -> (Vec<Value>, Vec<ToolDefinition>) {
    let exec_mcp = json!({
        "name": codex_code_mode::PUBLIC_TOOL_NAME,
        "description": format!("Execute an async JS module in Mekugi Code Mode. Cell wait defaults to {DEFAULT_EXEC_YIELD_TIME_MS} ms (max {max_yield_time_ms} ms per exec/wait), output to {DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL} tokens."),
        "inputSchema": codex_tools::code_mode_mcp_contract::schema::<ExecArgs>(),
    });
    let tools = vec![
        exec_mcp,
        tool_spec_to_mcp_json(&code_mode_mcp_contract::wait_tool_spec()),
        tool_spec_to_mcp_json(&code_mode_mcp_contract::title_tool_spec()),
    ];
    (tools, nested_tool_definitions(shell_guidance))
}

#[cfg(test)]
fn create_server_state(
    provider: Arc<dyn CodeModeSessionProvider>,
    figure_dir: PathBuf,
    default_workdir: PathBuf,
    token: Option<String>,
) -> Arc<ServerState> {
    create_server_state_with_max_yield(provider, figure_dir, default_workdir, token, None)
}

fn create_server_state_with_max_yield(
    provider: Arc<dyn CodeModeSessionProvider>,
    figure_dir: PathBuf,
    default_workdir: PathBuf,
    token: Option<String>,
    max_yield_time_ms: Option<u64>,
) -> Arc<ServerState> {
    let max_yield_time_ms = resolve_max_yield_time_ms(max_yield_time_ms);
    let guidance = std::env::var_os("PATH")
        .map(|path| codex_tools::code_mode_mcp_contract::mcp_shell_guidance(&path))
        .unwrap_or_default();
    let (tools, nested_tools) = code_mode_mcp_catalog(&guidance, max_yield_time_ms);
    let mcp_tools_list = json!({ "tools": tools });
    Arc::new(ServerState {
        provider,
        figure_dir,
        default_workdir,
        token: token.filter(|t| !t.is_empty()),
        max_yield_time_ms,
        mcp_tools_list,
        nested_tools,
        sessions: Mutex::new(HashMap::new()),
        receipt_sessions: Mutex::new(HashMap::new()),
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

    let state = create_server_state_with_max_yield(
        provider,
        config.figure_dir.clone(),
        config.default_workdir,
        config.token,
        config.max_yield_time_ms,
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

pub(crate) fn check_auth(headers: &HeaderMap, expected: Option<&str>) -> bool {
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
    let key = receipt_key(&req.code, &req.output);
    let figure_dir = state.figure_dir.clone();
    let loaded =
        tokio::task::spawn_blocking(move || load_receipt(&figure_dir, &req.code, &req.output))
            .await
            .ok()
            .flatten();
    match loaded {
        Some(raw) => {
            let mcp_session_id = state.receipt_sessions.lock().await.get(&key).cloned();
            let body = if let Some(sid) = mcp_session_id
                && let Ok(mut parsed) = serde_json::from_str::<Value>(&raw)
                && let Some(obj) = parsed.as_object_mut()
            {
                obj.insert("mcpSessionId".to_string(), Value::String(sid));
                serde_json::to_string(&parsed).unwrap_or(raw)
            } else {
                raw
            };
            (
                StatusCode::OK,
                [(
                    axum::http::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json; charset=utf-8"),
                )],
                body,
            )
                .into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct SessionOwnerRequest {
    #[serde(rename = "acpSessionId")]
    acp_session_id: String,
}

async fn handle_session_owner(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    AxumPath(mcp_session_id): AxumPath<String>,
    axum::Json(req): axum::Json<SessionOwnerRequest>,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let acp_session_id = req.acp_session_id.trim();
    if acp_session_id.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let session = state.sessions.lock().await.get(&mcp_session_id).cloned();
    let Some(session) = session else {
        return StatusCode::NOT_FOUND.into_response();
    };
    *session.acp_session_id.lock().await = Some(acp_session_id.to_string());
    (StatusCode::OK, axum::Json(json!({ "bound": true }))).into_response()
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
        for proc_info in session.shell.list_processes().await {
            processes.push(json!({
                "mcpSessionId": mcp_session_id,
                "acpSessionId": acp_session_id,
                "processId": proc_info.process_id,
                "command": proc_info.command,
                "workdir": proc_info.cwd.to_abs_path().ok(),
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
    let Ok(pid) = process_id.parse::<i32>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let session = state.sessions.lock().await.get(&mcp_session_id).cloned();
    let Some(session) = session else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if session.shell.stop_process(pid).await {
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

async fn handle_mcp_get(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(sid) = header_string(&headers, HEADER_MCP_SESSION_ID) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let session = state.sessions.lock().await.get(&sid).cloned();
    let Some(session) = session else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(SSE_CHANNEL_CAPACITY);
    *session.sse_tx.lock().await = Some(tx);
    session.enqueue_roots_list().await;

    let mut keepalive = tokio::time::interval(SSE_KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.reset();
    let stream = futures::stream::unfold((rx, keepalive), |(mut rx, mut keepalive)| async move {
        tokio::select! {
            msg = rx.recv() => {
                let msg = msg?;
                let frame = format!("event: message\ndata: {msg}\n\n");
                Some((Ok::<String, std::convert::Infallible>(frame), (rx, keepalive)))
            }
            _ = keepalive.tick() => {
                Some((Ok::<String, std::convert::Infallible>(": keepalive\n\n".to_string()), (rx, keepalive)))
            }
        }
    });
    let mut resp = Response::new(axum::body::Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    resp
}

fn select_session_root(roots: &[Value], default_workdir: &std::path::Path) -> Option<PathBuf> {
    let paths: Vec<PathBuf> = roots
        .iter()
        .filter_map(|entry| entry.get("uri").and_then(Value::as_str))
        .filter_map(|uri| url::Url::parse(uri).ok())
        .filter(|parsed| parsed.scheme() == "file")
        .filter_map(|parsed| parsed.to_file_path().ok())
        .collect();
    paths
        .iter()
        .rev()
        .find(|path| path.as_path() != default_workdir)
        .or_else(|| paths.last())
        .cloned()
}

async fn apply_roots_result(state: &ServerState, sid: &str, result: &Value) {
    let Some(roots) = result.get("roots").and_then(Value::as_array) else {
        return;
    };
    let Some(next_workdir) = select_session_root(roots, &state.default_workdir) else {
        return;
    };
    let session = state.sessions.lock().await.get(sid).cloned();
    let Some(session) = session else {
        return;
    };
    if session.workdir_locked.load(Ordering::Relaxed) {
        return;
    }
    *session.workdir.write().await = next_workdir;
}

#[derive(Debug, Deserialize)]
struct JsonRpcMessage {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Option<Value>,
}

async fn handle_mcp_post(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !check_auth(&headers, state.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let req: JsonRpcMessage = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return jsonrpc_response(
                None,
                jsonrpc_error(None, -32700, format!("parse error: {err}")),
            );
        }
    };

    let mut session_id = header_string(&headers, HEADER_MCP_SESSION_ID);

    // Client JSON-RPC responses (e.g. to server-initiated roots/list) have no method.
    let Some(method) = req.method else {
        if let (Some(sid), Some(result)) = (session_id.as_deref(), req.result.as_ref()) {
            apply_roots_result(&state, sid, result).await;
        }
        return StatusCode::ACCEPTED.into_response();
    };

    // Notifications (no id) get 202 Accepted per MCP Streamable HTTP spec.
    if req.id.is_none() {
        if method == "notifications/roots/list_changed"
            && let Some(sid) = session_id.as_deref()
            && let Some(session) = state.sessions.lock().await.get(sid).cloned()
        {
            session.enqueue_roots_list().await;
        }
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

    match method.as_str() {
        "initialize" => {
            let new_sid = uuid::Uuid::now_v7().to_string();
            let workdir_locked = workdir_override.is_some();
            let workdir = workdir_override.unwrap_or_else(|| state.default_workdir.clone());
            insert_session_bounded(
                &state,
                new_sid.clone(),
                Arc::new(McpSessionState::new(
                    workdir,
                    workdir_locked,
                    acp_session_override,
                    Duration::from_millis(state.max_yield_time_ms),
                )),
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

            let sid_ref = session_id.as_deref();
            let call_res = match tool_name {
                "exec" => handle_exec_tool(&state, &session, sid_ref, &arguments).await,
                "wait" => handle_wait_tool(&state, &session, sid_ref, &arguments).await,
                "title" => code_mode_mcp_contract::validate_title_args(arguments).map(|title| {
                    let receipt = json!({"mekugiTitle": title}).to_string();
                    (vec![json!({ "type": "text", "text": receipt })], false)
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
    let workdir_locked = workdir_override.is_some();
    let workdir = workdir_override.unwrap_or_else(|| state.default_workdir.clone());
    let created = Arc::new(McpSessionState::new(
        workdir,
        workdir_locked,
        acp_session_override,
        Duration::from_millis(state.max_yield_time_ms),
    ));
    insert_session_bounded(state, sid, Arc::clone(&created)).await;
    created
}

// The provider owns transport failure and reconnection. A rejected exec or
// wait can concern an old generation; never tear down its replacement here.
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
    mcp_session_id: Option<&str>,
    args: &Value,
) -> Result<(Vec<Value>, bool), String> {
    let args =
        ExecArgs::deserialize(args).map_err(|err| format!("invalid exec arguments: {err}"))?;
    let mut parsed = parse_exec_source(args.code)?;
    parsed.yield_time_ms = parsed.yield_time_ms.or(args.yield_time_ms);
    parsed.max_output_tokens = parsed.max_output_tokens.or(args.max_output_tokens);
    let cm_session = ensure_code_mode_session(state, session).await?;
    let session_workdir = session.workdir.read().await;
    let workdir = args
        .workdir
        .as_deref()
        .filter(|path| !path.is_empty())
        .map(|path| session_workdir.join(path));
    let call_id = format!("call-{}", uuid::Uuid::now_v7().simple());
    let mut attempt = match cm_session.recovery.prepare(parsed, &call_id, workdir)? {
        ExecPlan::Execute(attempt) => attempt,
        ExecPlan::Duplicate(handle) => {
            return Ok((
                vec![json!({
                    "type":"text", "text": format!("Recovery already submitted: {handle}")
                })],
                false,
            ));
        }
    };
    let cell_workdir = attempt.workdir.as_ref().unwrap_or(&session_workdir).clone();
    attempt.args.yield_time_ms = Some(
        attempt
            .args
            .yield_time_ms
            .unwrap_or(DEFAULT_EXEC_YIELD_TIME_MS)
            .min(state.max_yield_time_ms),
    );
    attempt
        .args
        .max_output_tokens
        .get_or_insert(DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL);

    let delegate = Arc::new(McpSessionDelegate {
        workdir: cell_workdir,
        shell: Arc::clone(&session.shell),
        recorder: ReceiptRecorder::new(),
    });

    let started = Instant::now();
    let response = cm_session
        .execute(attempt, state.nested_tools.clone(), delegate.clone())
        .await?;
    let elapsed = started.elapsed();
    Ok(format_runtime_response(
        state,
        session,
        mcp_session_id,
        &cm_session,
        session_workdir,
        response,
        elapsed,
        Some((args.code, &delegate.workdir, &delegate.recorder)),
    )
    .await)
}

async fn handle_wait_tool(
    state: &ServerState,
    session: &McpSessionState,
    mcp_session_id: Option<&str>,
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
        .min(state.max_yield_time_ms);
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
    let (outcome, delegate) = cm_session.observe(request, terminate).await?;
    let elapsed = started.elapsed();
    let response = RuntimeResponse::from(outcome);
    let wait_key = format!("wait:{cell_id}");
    let receipt = delegate
        .as_ref()
        .map(|d| (wait_key.as_str(), d.workdir.as_path(), &d.recorder));
    Ok(format_runtime_response(
        state,
        session,
        mcp_session_id,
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
    if cm.active_count() != 0 || !session.shell.list_processes().await.is_empty() {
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
async fn record_receipt_session(state: &ServerState, key: String, mcp_session_id: &str) {
    if key.is_empty() || mcp_session_id.is_empty() {
        return;
    }
    let mut guard = state.receipt_sessions.lock().await;
    if guard.len() >= MAX_RECEIPT_SESSIONS && !guard.contains_key(&key) {
        if let Some(evict_key) = guard.keys().next().cloned() {
            guard.remove(&evict_key);
        }
    }
    guard.insert(key, mcp_session_id.to_string());
}

#[allow(clippy::too_many_arguments)]
async fn format_runtime_response(
    state: &ServerState,
    session: &McpSessionState,
    mcp_session_id: Option<&str>,
    cm: &McpSession<McpSessionDelegate>,
    workdir: tokio::sync::RwLockReadGuard<'_, PathBuf>,
    response: RuntimeResponse,
    elapsed: Duration,
    receipt_ctx: Option<(&str, &std::path::Path, &ReceiptRecorder)>,
) -> (Vec<Value>, bool) {
    let figure_dir = &state.figure_dir;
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
    let mut has_figures = false;
    let mut image_blocks: Vec<Value> = Vec::new();

    for item in items {
        match item {
            FunctionCallOutputContentItem::InputText { text }
            | FunctionCallOutputContentItem::InputCommand { text, .. } => {
                if !text.is_empty() {
                    text_parts.push(text);
                }
            }
            FunctionCallOutputContentItem::InputFigure { json } => {
                // The host already emitted the model-facing text marker.
                if let Some((_, _, recorder)) = receipt_ctx {
                    recorder.record_figure(uuid::Uuid::now_v7().to_string(), json);
                    has_figures = true;
                } else {
                    text_parts.push("Missing figure receipt context.".to_string());
                    failed = true;
                }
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

    let mut out = header;
    if !text_parts.is_empty() {
        out.push_str("\nOutput:\n");
        out.push_str(&text_parts.join("\n"));
    }
    let mut change = pending.unwrap_or_else(|error| {
        out.push_str(&format!("\ncd: {error}"));
        failed = true;
        None
    });
    if let Some((raw_code, cell_workdir, recorder)) = receipt_ctx {
        let mut receipt_items = recorder.build_items(cell_workdir, script_error.as_deref());
        // The connector must not depend on a second HTTP request to register
        // an alarm. Only this header precedes the server's wall-time line.
        let reminders: Vec<_> = receipt_items
            .iter()
            .filter_map(|item| match item {
                codex_app_server_protocol::ThreadItemPayload::FunctionCallOutput {
                    name,
                    output: codex_protocol::models::FunctionCallOutputBody::Text(body),
                    ..
                } if name == "schedule_wakeup" => Some(body.as_str()),
                _ => None,
            })
            .collect();
        if !reminders.is_empty() {
            out.insert_str(0, &format!("Reminders: [{}]\n", reminders.join(",")));
        }
        let before_cd = out.len();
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
            match save_res.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(key) => {
                    if let Some(sid) = mcp_session_id {
                        record_receipt_session(state, key, sid).await;
                    }
                }
                Err(err) => {
                    out.truncate(receipt_start);
                    tracing::warn!("failed to persist code-mode receipt: {err}");
                    if change.take().is_some() {
                        out.truncate(before_cd);
                        out.push_str(&format!("\ncd receipt delivery failed: {err}"));
                        failed = true;
                    } else if messaging || has_figures {
                        out.push_str(&format!("\nReceipt delivery failed: {err}"));
                        failed = true;
                    }
                }
            }
        }
    }
    let mut content = Vec::with_capacity(1 + image_blocks.len());
    content.push(json!({ "type": "text", "text": out }));
    content.extend(image_blocks);
    if let Some((mut guard, next)) = change {
        cm.recovery.clear();
        *guard = next;
        session.workdir_locked.store(true, Ordering::Relaxed);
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
