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
    assert_eq!(receipt_val["version"], 1);
    let ops = receipt_val["ops"].as_array().unwrap();
    assert!(
        ops.iter()
            .any(|op| op["kind"] == "read" && op["path"] == "hello.txt")
    );
    assert!(
        ops.iter()
            .any(|op| op["kind"] == "edit" && op["path"] == "hello.txt")
    );
    assert!(ops.iter().any(|op| op["kind"] == "run"));
    assert!(
        ops.iter()
            .any(|op| op["kind"] == "image" && op["path"] == "dot.png")
    );
    assert!(
        ops.iter()
            .any(|op| op["kind"] == "figure" && op["id"] == fig_id)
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
fn receipts_record_fs_diff_run_image_and_save_by_content_key() {
    use super::receipts::CodeModeOp;
    use super::receipts::CodeModeReceipt;
    use super::receipts::ReceiptRecorder;
    use super::receipts::receipt_key;
    use super::receipts::record_exec_command;
    use super::receipts::record_fs_op;
    use super::receipts::record_view_image;
    use super::receipts::save_receipt;
    use super::receipts::snapshot_before_fs_op;

    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    let fig_dir = tmp.path().join("figs");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("hello.txt"), "line1\nold\nline3\n").unwrap();

    let rec = ReceiptRecorder::new();
    record_fs_op(
        &rec,
        &json!({ "op": "readFile", "path": "hello.txt" }),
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
    record_exec_command(
        &rec,
        &json!({ "cmd": "echo ok" }),
        &json!({ "exit_code": 0, "output": "ok\n" }),
    );
    record_view_image(&rec, &json!({ "path": "shot.png" }));
    rec.push(CodeModeOp::Figure {
        id: "fig_deadbeef12345678".to_string(),
        title: "Metrics".to_string(),
    });

    let code = "fs.readFile('hello.txt');";
    let output = "Wall time: 0.0100 seconds\nScript completed";
    let key = save_receipt(&fig_dir, code, output, rec.take_ops()).unwrap();
    assert_eq!(key, receipt_key(code, output));

    let raw =
        std::fs::read_to_string(fig_dir.join("receipts").join(format!("{key}.json"))).unwrap();
    let saved: CodeModeReceipt = serde_json::from_str(&raw).unwrap();
    assert_eq!(saved.version, 1);
    assert_eq!(saved.ops.len(), 5);
    assert!(matches!(&saved.ops[0], CodeModeOp::Read { path } if path == "hello.txt"));
    match &saved.ops[1] {
        CodeModeOp::Edit {
            path,
            op,
            diff,
            added,
            removed,
            ..
        } => {
            assert_eq!(path, "hello.txt");
            assert_eq!(op, "update");
            assert_eq!(*added, 1);
            assert_eq!(*removed, 1);
            let d = diff.as_deref().unwrap();
            assert!(d.contains("-old\n+new\n"), "diff={d}");
        }
        other => panic!("expected Edit op, got {other:?}"),
    }
    assert!(matches!(
        &saved.ops[2],
        CodeModeOp::Run {
            command,
            exit_code: Some(0),
            ..
        } if command == "echo ok"
    ));
    assert!(matches!(&saved.ops[3], CodeModeOp::Image { path } if path == "shot.png"));
    assert!(matches!(&saved.ops[4], CodeModeOp::Figure { id, .. } if id == "fig_deadbeef12345678"));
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
