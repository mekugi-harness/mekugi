use std::sync::Arc;

use codex_code_mode::ProcessOwnedGrpcCodeModeSessionProvider;
use reqwest::StatusCode;
use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::build_router;
use super::create_server_state;
use super::shutdown_all_sessions;

async fn post_mcp(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    session_id: Option<&str>,
    workdir: Option<&str>,
    payload: Value,
) -> (StatusCode, Option<String>, Value) {
    let mut req = client
        .post(url)
        .header("authorization", format!("Bearer {token}"))
        .json(&payload);
    if let Some(sid) = session_id {
        req = req.header("mcp-session-id", sid);
    }
    if let Some(wd) = workdir {
        req = req.header("x-mekugi-workdir", wd);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    (status, sid, body)
}

#[tokio::test]
async fn code_mode_mcp_executes_fs_shell_and_figures_end_to_end() {
    let host_bin = codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")
        .expect("codex-code-mode-host binary must be built for this test");
    let tmp = TempDir::new().unwrap();
    let figure_dir = tmp.path().join("figures");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    let provider = Arc::new(ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
        host_bin,
    ));
    let state = create_server_state(
        provider,
        figure_dir.clone(),
        workspace.clone(),
        Some("secret-tok".to_string()),
    );
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let server_task = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.clone().cancelled_owned())
            .into_future(),
    );

    let client = reqwest::Client::new();
    let base_url = format!("http://{addr}");
    let mcp_url = format!("{base_url}/mcp");

    // Reject unauthenticated POST /mcp.
    let unauth = client.post(&mcp_url).json(&json!({})).send().await.unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Initialize MCP session with workspace workdir header.
    let (status, sid, init_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        None,
        Some(workspace.to_str().unwrap()),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sid = sid.expect("mcp-session-id header");
    assert_eq!(
        init_body["result"]["serverInfo"]["name"],
        "mekugi-code-mode"
    );

    // tools/list returns exec, wait, request_user_input_async, and send_message_to_user_async.
    let (status, _, list_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tools = list_body["result"]["tools"].as_array().unwrap();
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        tool_names,
        vec![
            "exec",
            "wait",
            "request_user_input_async",
            "send_message_to_user_async",
            "schedule_wakeup",
            "switch_project",
        ]
    );
    let exec_desc = tools[0]["description"].as_str().unwrap();
    assert!(exec_desc.contains("Mekugi Code Mode"));
    assert!(
        exec_desc.len() < 300,
        "exec MCP description should stay compact (contract lives in agent instructions), got {} bytes",
        exec_desc.len()
    );
    assert!(!exec_desc.contains("### `fs`"));
    assert!(!exec_desc.contains("exec tool declaration:"));

    // Write a tiny valid 1x1 PNG so tools.view_image + image() can be tested end-to-end.
    const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";
    let png_bytes =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, TINY_PNG_B64).unwrap();
    std::fs::write(workspace.join("dot.png"), png_bytes).unwrap();

    // Run exec cell exercising fs.writeFile, utils.replaceFile, tools.exec_command,
    // background + tools.wait_command, tools.view_image + image(), and figure(spec).
    let code = r#"
await fs.writeFile("hello.txt", "hello world\n");
await utils.replaceFile("hello.txt", "world", "mekugi");
const content = await fs.readFile("hello.txt", "utf8");
const sh = await tools.exec_command({ cmd: "printf 'shell-ok'" });
const bg = await tools.exec_command({ cmd: "printf 'bg-ok'", background: true });
const waited = await tools.wait_command({ session_ids: [bg.session_id], wait_mode: "all" });
const img = await tools.view_image({ path: "dot.png" });
image(img.image_url);
figure({ type: "status", title: "Built-in Check", items: [{ label: "fs", state: "passed" }] });
text("CONTENT=" + content.trim() + " SHELL=" + sh.output.trim() + " BG=" + waited.results[0].output.trim());
"#;
    let (status, _, call_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "exec", "arguments": { "code": code } }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let content_blocks = call_body["result"]["content"].as_array().unwrap();
    let text = content_blocks[0]["text"].as_str().unwrap_or("");
    assert_eq!(call_body["result"]["isError"], false, "exec failed: {text}");
    assert!(
        text.contains("CONTENT=hello mekugi SHELL=shell-ok BG=bg-ok"),
        "unexpected exec output: {text}"
    );
    assert!(
        content_blocks
            .iter()
            .any(|b| b["type"] == "image" && b["mimeType"] == "image/png"),
        "expected MCP image content block in exec response: {content_blocks:?}"
    );
    assert!(
        text.contains("Figure saved. Embed it in your reply on its own line as [Figure: Built-in Check](mekugi:figure/fig_"),
        "missing saved figure link in output: {text}"
    );

    // Extract figure id and verify persisted JSON + GET /figures/{id}.
    let fig_prefix = "mekugi:figure/";
    let start = text.find(fig_prefix).unwrap() + fig_prefix.len();
    let end = text[start..].find(')').unwrap() + start;
    let fig_id = &text[start..end];
    assert!(figure_dir.join(format!("{fig_id}.json")).is_file());

    let fig_resp = client
        .get(format!("{base_url}/figures/{fig_id}"))
        .header("authorization", "Bearer secret-tok")
        .send()
        .await
        .unwrap();
    assert_eq!(fig_resp.status(), StatusCode::OK);
    let fig_val: Value = fig_resp.json().await.unwrap();
    assert_eq!(fig_val["title"], "Built-in Check");

    // Verify POST /receipts/lookup auth, miss, and structured ops hit.
    let unauth_receipt = client
        .post(format!("{base_url}/receipts/lookup"))
        .json(&json!({ "code": code, "output": text }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_receipt.status(), StatusCode::UNAUTHORIZED);

    let miss_receipt = client
        .post(format!("{base_url}/receipts/lookup"))
        .header("authorization", "Bearer secret-tok")
        .json(&json!({ "code": "unknown();", "output": "none" }))
        .send()
        .await
        .unwrap();
    assert_eq!(miss_receipt.status(), StatusCode::NOT_FOUND);

    let receipt_resp = client
        .post(format!("{base_url}/receipts/lookup"))
        .header("authorization", "Bearer secret-tok")
        .json(&json!({ "code": code, "output": text }))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt_resp.status(), StatusCode::OK);
    let receipt_val: Value = receipt_resp.json().await.unwrap();
    assert_eq!(receipt_val["version"], 2);
    let items = receipt_val["items"].as_array().unwrap();
    // hello.txt was edited in the same cell, so its read-before-edit is suppressed.
    assert!(
        !items.iter().any(|it| it["type"] == "commandExecution"
            && it["command"]
                .as_str()
                .is_some_and(|cmd| cmd.starts_with("fs.readFile") && cmd.contains("hello.txt"))),
        "mutated file read should be suppressed: {items:?}"
    );
    assert!(
        items.iter().any(|it| it["type"] == "fileChange"
            && it["changes"]
                .as_array()
                .is_some_and(|cs| cs.iter().any(|c| c["path"] == "hello.txt"))),
        "expected fileChange for hello.txt: {items:?}"
    );
    assert!(
        items.iter().any(|it| it["type"] == "commandExecution"),
        "expected commandExecution: {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|it| it["type"] == "imageView" && it["path"] == "dot.png"),
        "expected imageView for dot.png: {items:?}"
    );
    let expected_fig_item_id = format!("code-mode-figure:{fig_id}");
    assert!(
        items.iter().any(|it| it["type"] == "functionCallOutput"
            && it["id"] == expected_fig_item_id
            && it["name"] == "figure"),
        "expected figure functionCallOutput: {items:?}"
    );

    // request_user_input_async allocates session-unique IDs and validates preview_figure.
    let (status, _, ask_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "request_user_input_async",
                "arguments": {
                    "questions": [{
                        "header": "Target",
                        "question": "Which target should we build?",
                        "options": [
                            {
                                "label": "Linux",
                                "recommended": true,
                                "preview_figure": {
                                    "type": "status",
                                    "title": "Linux",
                                    "items": [{ "label": "amd64", "state": "passed" }]
                                }
                            },
                            { "label": "macOS", "preview": "arm64 bundle" }
                        ]
                    }]
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ask_body["result"]["isError"], false);
    let ask_json: Value =
        serde_json::from_str(ask_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ask_json["ids"], json!(["q1"]));
    assert!(ask_json["preview_figures"]["q1:0"].is_string());

    // Second request_user_input_async increments to q2.
    let (status, _, ask2_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "request_user_input_async",
                "arguments": {
                    "questions": [{ "question": "Proceed with deploy?" }]
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ask2_body["result"]["isError"], false);
    let ask2_json: Value =
        serde_json::from_str(ask2_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ask2_json, json!({ "ids": ["q2"] }));

    // send_message_to_user_async accepts non-empty messages and rejects empty ones.
    let (status, _, msg_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "send_message_to_user_async",
                "arguments": { "message": "Builds are green." }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(msg_body["result"]["isError"], false);
    assert_eq!(
        msg_body["result"]["content"][0]["text"],
        r#"{"accepted":true}"#
    );

    let (status, _, empty_msg_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "send_message_to_user_async",
                "arguments": { "message": "   " }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty_msg_body["result"]["isError"], true);

    // schedule_wakeup validates after/at and returns id + at.
    let (status, _, wake_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "schedule_wakeup",
                "arguments": { "after": "15m", "reason": "Check deploy" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wake_body["result"]["isError"], false);
    let wake_payload: Value =
        serde_json::from_str(wake_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(wake_payload["id"], "w1");
    assert!(wake_payload["at"].as_str().is_some());

    let (status, _, bad_wake_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "schedule_wakeup",
                "arguments": { "after": "0s" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_wake_body["result"]["isError"], true);

    // switch_project canonicalizes an existing absolute directory and updates session workdir.
    let other_dir = TempDir::new().unwrap();
    let other_canon = std::fs::canonicalize(other_dir.path()).unwrap();
    let (status, _, switch_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "switch_project",
                "arguments": { "cwd": other_dir.path().to_string_lossy() }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(switch_body["result"]["isError"], false);
    assert_eq!(
        switch_body["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
        format!("Project: {}", other_canon.display())
    );

    let (status, _, bad_switch_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "switch_project",
                "arguments": { "cwd": "relative/path" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_switch_body["result"]["isError"], true);

    shutdown_all_sessions(&state).await;
    shutdown.cancel();
    let _ = server_task.await;
}

#[tokio::test]
async fn pty_manager_does_not_reinsert_cancelled_or_shutdown_processes() {
    let tmp = TempDir::new().unwrap();
    let pty = super::pty::PtyManager::new();
    let cancel = CancellationToken::new();
    let cancel_soon = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        cancel_soon.cancel();
    });

    let err = pty
        .exec_command(
            &json!({ "cmd": "sleep 30", "yield_time_ms": 5000 }),
            tmp.path(),
            cancel,
        )
        .await
        .unwrap_err();
    assert!(err.contains("cancelled"), "unexpected err: {err}");
    assert_eq!(pty.tracked_session_count().await, 0);

    // After shutdown_all, new exec calls are rejected cleanly.
    pty.shutdown_all().await;
    let shutdown_err = pty
        .exec_command(
            &json!({ "cmd": "printf hi", "yield_time_ms": 1000 }),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(
        shutdown_err.contains("shutting down"),
        "unexpected err: {shutdown_err}"
    );
    assert_eq!(pty.tracked_session_count().await, 0);
}

#[test]
fn receipts_emit_native_thread_items_suppress_mutated_reads_and_save_by_key() {
    use super::receipts::CodeModeReceipt;
    use super::receipts::ReceiptRecorder;
    use super::receipts::load_receipt;
    use super::receipts::receipt_key;
    use super::receipts::record_exec_command;
    use super::receipts::record_fs_op;
    use super::receipts::record_view_image;
    use super::receipts::save_receipt;
    use super::receipts::snapshot_before_fs_op;
    use codex_app_server_protocol::CommandAction;
    use codex_app_server_protocol::CommandExecutionStatus;
    use codex_app_server_protocol::PatchChangeKind;
    use codex_app_server_protocol::ThreadItemPayload;
    use codex_protocol::models::FunctionCallOutputBody;

    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    let fig_dir = tmp.path().join("figs");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("hello.txt"), "line1\nold\nline3\n").unwrap();

    let rec = ReceiptRecorder::new();
    // Standalone read (not mutated) is preserved and deduplicated.
    record_fs_op(
        &rec,
        &json!({ "op": "readFile", "path": "notes.txt" }),
        &json!({ "value": "notes" }),
        None,
    );
    record_fs_op(
        &rec,
        &json!({ "op": "readFile", "path": "./notes.txt" }),
        &json!({ "value": "notes" }),
        None,
    );
    // Read-before-edit (e.g. utils.replaceFile) on hello.txt is suppressed.
    record_fs_op(
        &rec,
        &json!({ "op": "readFile", "path": "./hello.txt" }),
        &json!({ "value": "line1\nold\nline3\n" }),
        None,
    );
    let write_args = json!({
        "op": "writeFile",
        "path": "hello.txt",
        "data": "line1\nnew\nline3\n",
    });
    let before = snapshot_before_fs_op(&write_args, &ws);
    record_fs_op(&rec, &write_args, &json!({ "value": null }), before);

    // New file write emits PatchChangeKind::Add.
    let create_args = json!({
        "op": "writeFile",
        "path": "created.txt",
        "data": "a\nb\n",
    });
    let before_create = snapshot_before_fs_op(&create_args, &ws);
    record_fs_op(&rec, &create_args, &json!({ "value": null }), before_create);

    // Search command uses codex-shell-command parse_command + exit-1 no-match handling.
    record_exec_command(
        &rec,
        &json!({ "cmd": "rg needle src/" }),
        &json!({ "exit_code": 1, "output": "" }),
    );
    record_view_image(&rec, &json!({ "path": "shot.png" }));
    rec.record_figure(
        "fig_deadbeef12345678".to_string(),
        r#"{"version":1,"type":"metrics","title":"Metrics","items":[]}"#.to_string(),
    );

    let items = rec.build_items(&ws, Some("Error: boom"));
    let code = "fs.readFile('notes.txt');";
    let output = "Wall time: 0.0100 seconds\nScript failed:\nError: boom";
    let key = save_receipt(&fig_dir, code, output, items).unwrap();
    assert_eq!(key, receipt_key(code, output));

    let raw = load_receipt(&fig_dir, code, output).expect("receipt should load");
    let saved: CodeModeReceipt = serde_json::from_str(&raw).unwrap();
    assert_eq!(saved.version, 2);
    assert_eq!(saved.items.len(), 7);

    // 0: standalone deduplicated Read CommandExecution for notes.txt only
    match &saved.items[0] {
        ThreadItemPayload::CommandExecution {
            command_actions,
            status,
            ..
        } => {
            assert_eq!(*status, CommandExecutionStatus::Completed);
            assert_eq!(command_actions.len(), 1);
            assert!(matches!(
                &command_actions[0],
                CommandAction::Read { name, .. } if name == "notes.txt"
            ));
        }
        other => panic!("expected Read CommandExecution, got {other:?}"),
    }

    // 1: Update FileChange on hello.txt
    match &saved.items[1] {
        ThreadItemPayload::FileChange { changes, .. } => {
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].path, "hello.txt");
            assert_eq!(changes[0].kind, PatchChangeKind::Update { move_path: None });
            assert!(
                changes[0].diff.contains("-old\n+new\n"),
                "diff={}",
                changes[0].diff
            );
        }
        other => panic!("expected Update FileChange, got {other:?}"),
    }

    // 2: Add FileChange on created.txt
    match &saved.items[2] {
        ThreadItemPayload::FileChange { changes, .. } => {
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].path, "created.txt");
            assert_eq!(changes[0].kind, PatchChangeKind::Add);
            assert!(
                changes[0].diff.contains("+a\n+b\n"),
                "diff={}",
                changes[0].diff
            );
        }
        other => panic!("expected Add FileChange, got {other:?}"),
    }

    // 3: rg no-match (exit 1) parsed as Search + Completed
    match &saved.items[3] {
        ThreadItemPayload::CommandExecution {
            command_actions,
            status,
            exit_code,
            ..
        } => {
            assert_eq!(*status, CommandExecutionStatus::Completed);
            assert_eq!(*exit_code, Some(1));
            assert!(matches!(
                command_actions.first(),
                Some(CommandAction::Search { query: Some(q), .. }) if q == "needle"
            ));
        }
        other => panic!("expected Search CommandExecution, got {other:?}"),
    }

    // 4: ImageView
    assert!(matches!(
        &saved.items[4],
        ThreadItemPayload::ImageView { path, .. } if path.as_str() == "shot.png"
    ));

    // 5: Figure FunctionCallOutput
    assert!(matches!(
        &saved.items[5],
        ThreadItemPayload::FunctionCallOutput {
            id,
            name,
            namespace: Some(ns),
            output: FunctionCallOutputBody::Text(body),
            ..
        } if id == "code-mode-figure:fig_deadbeef12345678"
            && name == "figure"
            && ns == "functions"
            && body.contains("Metrics")
    ));

    // 6: Script error FunctionCallOutput
    assert!(matches!(
        &saved.items[6],
        ThreadItemPayload::FunctionCallOutput {
            id,
            name,
            namespace: Some(ns),
            output: FunctionCallOutputBody::Text(body),
            ..
        } if id.starts_with("code-mode-error:")
            && name == "exec"
            && ns == "functions"
            && body == "Error: boom"
    ));
}

#[tokio::test]
async fn pty_manager_lists_and_stops_background_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let pty = super::pty::PtyManager::new();
    let res = pty
        .exec_command(
            &json!({
                "cmd": "sleep 30",
                "background": true,
            }),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let sid = res["session_id"].as_u64().expect("session_id");
    let listed = pty.list_processes().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].process_id, sid.to_string());
    assert_eq!(listed[0].command, "sleep 30");

    assert!(pty.stop_process(sid).await);
    assert!(!pty.stop_process(sid).await);
    assert!(pty.list_processes().await.is_empty());
}

#[test]
fn mcp_max_yield_time_stays_below_three_minute_client_timeout() {
    assert_eq!(super::MAX_YIELD_TIME_MS, 120_000);
    assert!(super::MAX_YIELD_TIME_MS < 180_000);
}

#[tokio::test]
async fn schedule_wakeup_and_switch_project_work_over_mcp() {
    let tmp = TempDir::new().unwrap();
    let figure_dir = tmp.path().join("figures");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    let provider = Arc::new(ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
        std::path::PathBuf::from("/bin/true"),
    ));
    let state = create_server_state(
        provider,
        figure_dir,
        workspace.clone(),
        Some("secret-tok".to_string()),
    );
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let server_task = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.clone().cancelled_owned())
            .into_future(),
    );

    let client = reqwest::Client::new();
    let mcp_url = format!("http://{addr}/mcp");

    let (status, sid, _) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        None,
        Some(workspace.to_str().unwrap()),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sid = sid.expect("mcp-session-id header");

    let (status, _, list_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tool_names: Vec<&str> = list_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "exec",
            "wait",
            "request_user_input_async",
            "send_message_to_user_async",
            "schedule_wakeup",
            "switch_project",
        ]
    );

    let (status, _, wake_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "schedule_wakeup",
                "arguments": { "after": "15m", "reason": "Check deploy" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wake_body["result"]["isError"], false);
    let wake_payload: Value =
        serde_json::from_str(wake_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(wake_payload["id"], "w1");
    assert!(wake_payload["at"].as_str().is_some());

    let (status, _, bad_wake_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "schedule_wakeup",
                "arguments": { "after": "0s" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_wake_body["result"]["isError"], true);

    let other_dir = TempDir::new().unwrap();
    let other_canon = std::fs::canonicalize(other_dir.path()).unwrap();
    let (status, _, switch_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "switch_project",
                "arguments": { "cwd": other_dir.path().to_string_lossy() }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(switch_body["result"]["isError"], false);
    assert_eq!(
        switch_body["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
        format!("Project: {}", other_canon.display())
    );
    let current_wd = state
        .sessions
        .lock()
        .await
        .get(&sid)
        .unwrap()
        .workdir
        .lock()
        .await
        .clone();
    assert_eq!(current_wd, other_canon);

    let (status, _, bad_switch_body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "switch_project",
                "arguments": { "cwd": "relative/path" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_switch_body["result"]["isError"], true);

    shutdown_all_sessions(&state).await;
    shutdown.cancel();
    let _ = server_task.await;
}
