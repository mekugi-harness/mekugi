use std::sync::Arc;

use codex_code_mode::CellId;
use codex_code_mode::ProcessOwnedGrpcCodeModeSessionProvider;
use core_test_support::validate_tool_schema;
use reqwest::StatusCode;
use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::build_router;
use super::create_server_state;
use super::receipts::load_receipt;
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
        use base64::Engine;
        req = req.header(
            "x-mekugi-workdir-base64",
            base64::engine::general_purpose::STANDARD.encode(wd),
        );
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
async fn recovery_survives_yield_and_applies_only_to_the_originating_session() {
    let host = codex_utils_cargo_bin::cargo_bin("codex-code-mode-host").unwrap();
    let workspace = TempDir::new().unwrap();
    let root = workspace.path().to_path_buf();
    let state = create_server_state(
        Arc::new(ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
            host,
        )),
        root.join("figures"),
        root.clone(),
        None,
    );
    let session = super::McpSessionState::new(
        root.clone(),
        false,
        None,
        std::time::Duration::from_millis(super::MAX_YIELD_TIME_MS),
    );
    let subdir = root.join("override");
    std::fs::create_dir(&subdir).unwrap();
    let other = super::McpSessionState::new(
        root,
        false,
        None,
        std::time::Duration::from_millis(super::MAX_YIELD_TIME_MS),
    );
    let code = format!(
        "// {}\nconst n = ;\nawait fs.writeFile('result', String(n));\ntext('abcdef'.repeat(n));",
        "x".repeat(1500)
    );
    let (start, failed) = super::handle_exec_tool(
        &state,
        &session,
        None,
        &json!({
            "code": code, "workdir": "override", "yield_time_ms": 0, "max_output_tokens": 32
        }),
    )
    .await
    .unwrap();
    assert!(!failed);
    let cell = start[0]["text"]
        .as_str()
        .unwrap()
        .split_once("Script running with cell ID ")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let (result, failed) =
        super::handle_wait_tool(&state, &session, None, &json!({"cell_id":cell}))
            .await
            .unwrap();
    assert!(failed);
    let diagnostic = result[0]["text"].as_str().unwrap();
    assert_eq!(diagnostic.matches("Recover: ").count(), 1, "{diagnostic}");
    let pragma = diagnostic
        .split_once("Recover: ")
        .unwrap()
        .1
        .split_once(" then ")
        .unwrap()
        .0;
    let edit = format!("{pragma}\n@@ 2\n-const n = ;\n+const n = 1000;");
    let args = json!({"code": edit, "yield_time_ms": 10000});
    assert!(
        super::handle_exec_tool(&state, &other, None, &args)
            .await
            .is_err()
    );
    let invalid = json!({"code": format!("{pragma}\n@@ 1\n-const n = ;\n+const n = 10;")});
    assert!(
        super::handle_exec_tool(&state, &session, None, &invalid)
            .await
            .is_err()
    );
    let (fixed, failed) = super::handle_exec_tool(&state, &session, None, &args)
        .await
        .unwrap();
    let text = fixed[0]["text"].as_str().unwrap();
    assert!(
        !failed && text.contains("Script completed") && text.contains("truncated"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(subdir.join("result")).unwrap(),
        "1000"
    );
    assert!(!workspace.path().join("result").exists());
    let mut redirected = args.clone();
    redirected["workdir"] = json!(".");
    assert!(
        super::handle_exec_tool(&state, &session, None, &redirected)
            .await
            .is_err()
    );
    let (duplicate, failed) = super::handle_exec_tool(&state, &session, None, &args)
        .await
        .unwrap();
    assert!(!failed && duplicate[0]["text"].as_str().unwrap().contains("cell ID"));
    session.shutdown().await;
    other.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stale_recovery_cannot_discard_state_on_a_reconnected_host() -> anyhow::Result<()> {
    use codex_code_mode::CodeModeProcessMetricsSample;
    use core_test_support::code_mode_host::CodeModeHostRecorder;

    let recorder = CodeModeHostRecorder::new()?;
    let workspace = TempDir::new()?;
    let root = workspace.path().to_path_buf();
    let state = create_server_state(
        Arc::new(ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
            recorder.program(),
        )),
        root.join("figures"),
        root.clone(),
        None,
    );
    let session = super::McpSessionState::new(
        root,
        false,
        None,
        std::time::Duration::from_millis(super::MAX_YIELD_TIME_MS),
    );
    let exec = async |code: &str| {
        super::handle_exec_tool(&state, &session, None, &json!({"code": code})).await
    };
    let source = format!("// {}\nconst n = ;\ntext(n);", "x".repeat(1500));
    let (failure, failed) = exec(&source).await.unwrap();
    assert!(failed);
    let pragma = failure[0]["text"]
        .as_str()
        .unwrap()
        .split_once("Recover: ")
        .unwrap()
        .1
        .split_once(" then ")
        .unwrap()
        .0;

    // Drop the idle host, not the MCP session. There are no stored values
    // or active cells yet, so an ordinary exec can reconnect losslessly.
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &recorder.pid()?.to_string()])
            .status()?
            .success()
    );
    while !matches!(
        state.provider.sample_process_metrics().await,
        Ok(CodeModeProcessMetricsSample::NotRunning)
    ) {
        tokio::task::yield_now().await;
    }
    let (_, failed) = exec("store('fresh', 42);").await.unwrap();
    assert!(!failed);
    assert_eq!(recorder.invocations()?.len(), 2);
    let edit = format!("{pragma}\n@@ 2\n-const n = ;\n+const n = 1;");
    let rejected = exec(&edit).await.unwrap_err();
    assert!(
        rejected.contains("stale code-mode host generation"),
        "{rejected}"
    );
    let (result, failed) = exec("text(load('fresh'));").await.unwrap();
    let text = result[0]["text"].as_str().unwrap();
    assert!(!failed && text.ends_with("42"), "{text}");
    session.shutdown().await;
    Ok(())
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
    assert_eq!(tool_names, vec!["exec", "wait", "schedule_wakeup", "title"]);
    let title = &tools[3];
    assert_eq!(title["inputSchema"]["required"], json!(["title"]));
    assert!(!title["description"].as_str().unwrap().starts_with("({"));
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
    // background + tools.wait_command, tools.view_image + image(), and a UI block.
    let shell = codex_core::code_mode_mcp_contract::native_shell_tool_specs();
    let mut expected = shell.iter().map(|spec| spec.name()).collect::<Vec<_>>();
    expected.extend([
        codex_code_mode::REQUEST_USER_INPUT_ASYNC_TOOL_NAME,
        codex_code_mode::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME,
        "view_image",
    ]);
    expected.sort_unstable();
    let code = r#"
const names = ALL_TOOLS.map(t => t.name).sort();
if (JSON.stringify(names) !== JSON.stringify(EXPECTED_TOOLS))
  throw Error("unexpected nested tools: " + names);
await fs.writeFile("hello.txt", "hello world\n");
await utils.replaceFile("hello.txt", "world", "mekugi");
const content = await fs.readFile("hello.txt", "utf8");
const signature = name => ALL_TOOLS.find(t => t.name === name).signature;
if (!signature("exec_command").startsWith("exec_command(cmd: string, options?: {") ||
    !signature("exec_command").includes("max_output_tokens") ||
    !signature("wait_command").includes("wake_reason"))
  throw Error("missing unified exec signatures");
const sh = await tools.exec_command("printf 'shell-ok'", { max_output_tokens: 100 });
const job = await tools.exec_command({ cmd: "printf 'bg-ok'", background: true });
const waited = await tools.wait_command({});
if (sh.status !== "completed" || job.handoff_reason !== "requested" ||
    waited.wake_reason !== "completed" || waited.pending.length ||
    (await tools.wait_command({})).results.length)
  throw Error("unexpected command lifecycle");
const reread = await tools.wait_command({session_ids:[job.session_id]});
if (reread.results[0].chunk_id !== waited.results[0].chunk_id)
  throw Error("wait did not retain the same completed command");
image(await tools.view_image("dot.png"));
ui`<Text>Built-in Check</Text>`;
text("CONTENT=" + content.trim() + " SHELL=" + sh.output.trim() + " BG=" + waited.results[0].output.trim());
"#.replace("EXPECTED_TOOLS", &json!(expected).to_string());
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
    assert_eq!(text.matches("[figure: ui]").count(), 1);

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
    let figure = items
        .iter()
        .find(|it| it["type"] == "functionCallOutput" && it["name"] == "figure")
        .unwrap();
    let fig_val: Value = serde_json::from_str(figure["output"].as_str().unwrap()).unwrap();
    assert_eq!(fig_val["type"], "ui");
    assert_eq!(
        fig_val["nodes"][0]["children"][0]["props"]["value"],
        "Built-in Check"
    );

    let code = r#"
text(await tools.request_user_input_async({questions:[{
    question: "Build target?", body_ui: "<Heading>Targets</Heading>", options: [
        {label:"Linux", recommended:true, preview_ui:"<Badge>amd64</Badge>"},
        {label:"macOS",preview:"arm64 bundle"}
    ]
}]}));
text(await tools.send_message_to_user_async({message:" Builds are green.\n```mekugi-ui\n<Badge>Passed</Badge>\n``` "}));
"#;
    let call_result = async |name: &str, args: Value| {
        let (_,_,mut body) = post_mcp(&client,&mcp_url,"secret-tok",Some(&sid),None,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":name,"arguments":args}})).await;
        body["result"].take()
    };
    let call = async |name: &str, args: Value| {
        let result = call_result(name, args).await;
        assert_eq!(result["isError"], false, "{result}");
        result["content"][0]["text"].as_str().unwrap().to_string()
    };
    let output = call("exec", json!({"code":code})).await;
    assert!(output.contains(r#"{"accepted":true}"#));
    let receipt: Value =
        serde_json::from_str(&load_receipt(&figure_dir, code, &output).unwrap()).unwrap();
    let items = &receipt["items"];
    assert_eq!(items[0]["type"], "agentMessage");
    assert_eq!(items[0]["delivery"], "async");
    let q = &items[0]["questions"][0];
    let first_id = q["id"].as_str().unwrap();
    assert!(
        output.contains(&json!({"ids":[first_id]}).to_string()),
        "{output}"
    );
    assert_eq!(q["options"][0]["preview"]["kind"], "figure");
    assert_eq!(
        q["options"][0]["preview"]["figure"],
        codex_code_mode::compile_ui("<Badge>amd64</Badge>").unwrap()
    );
    let body = codex_code_mode::compile_ui("<Heading>Targets</Heading>").unwrap();
    let status = codex_code_mode::compile_ui("<Badge>Passed</Badge>").unwrap();
    assert_eq!(items[0]["text"], format!("```mekugi-view\n{body}\n```"));
    assert_eq!(
        items[1]["text"],
        format!("Builds are green.\n```mekugi-view\n{status}\n```")
    );
    for display in [
        "Build target?",
        "amd64",
        "Targets",
        "Builds are green.",
        "mekugi-view",
    ] {
        assert!(!output.contains(display), "{output}");
    }

    let output = call(
        "exec",
        json!({"yield_time_ms":0, "code":r#"
try { await tools.send_message_to_user_async({message:" "}); } catch(e) { text(String(e)); }
text(await tools.request_user_input_async({questions:[{question:"Deploy?"}]}));
"#}),
    )
    .await;
    let id = output
        .split_once("Script running with cell ID ")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let output = call("wait", json!({"cell_id":id})).await;
    assert!(output.contains("message must not be empty"), "{output}");
    let receipt: Value =
        serde_json::from_str(&load_receipt(&figure_dir, &format!("wait:{id}"), &output).unwrap())
            .unwrap();
    let second_id = receipt["items"][0]["questions"][0]["id"].as_str().unwrap();
    assert_ne!(first_id, second_id);
    assert!(
        output.contains(&json!({"ids":[second_id]}).to_string()),
        "{output}"
    );

    // A delivery failure must not strand a running cell or hide its output.
    std::fs::rename(figure_dir.join("receipts"), figure_dir.join("previous")).unwrap();
    std::fs::write(figure_dir.join("receipts"), "").unwrap();
    let (_, _, view) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","id":70,"method":"tools/call","params":{
            "name":"exec","arguments":{"code":"ui`<Text>Delivery check</Text>`;"}
        }}),
    )
    .await;
    assert_eq!(view["result"]["isError"], true, "{view}");
    assert!(
        view["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Receipt delivery failed:"),
        "{view}"
    );
    let (_, _, body) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{
            "name":"exec","arguments":{"yield_time_ms":0,"code":r#"
await tools.send_message_to_user_async({message:"Running"});
text("progress");
text("done");
"#}}}),
    )
    .await;
    let result = &body["result"];
    let output = result["content"][0]["text"].as_str().unwrap();
    let id = output
        .split_once("Script running with cell ID ")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let (_, _, waited) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{
            "name":"wait","arguments":{"cell_id":id}
        }}),
    )
    .await;
    let completed = &waited["result"];
    let final_output = completed["content"][0]["text"].as_str().unwrap();
    assert!(
        final_output.contains("progress") && final_output.contains("done"),
        "{final_output}"
    );
    // The callback can race delivery of the initial yield. Whichever
    // observation carried the receipt must surface the failure.
    let failed = if result["isError"] == true {
        result
    } else {
        completed
    };
    assert_eq!(failed["isError"], true, "{failed}");
    assert!(
        failed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Receipt delivery failed:"),
        "{failed}"
    );

    std::fs::remove_file(figure_dir.join("receipts")).unwrap();
    std::fs::rename(figure_dir.join("previous"), figure_dir.join("receipts")).unwrap();

    for (args, error) in [
        (json!({"title":"  Restore drafts  "}), false),
        (json!({"title":" "}), true),
        (json!({"title":"x", "threadId":"other"}), true),
        (json!({"title":1}), true),
    ] {
        let (_, _, body) = post_mcp(
            &client,
            &mcp_url,
            "secret-tok",
            Some(&sid),
            None,
            json!({"jsonrpc":"2.0","id":80,"method":"tools/call",
                "params":{"name":"title","arguments":args}}),
        )
        .await;
        assert_eq!(body["result"]["isError"], error);
        if !error {
            assert_eq!(
                body["result"]["content"][0]["text"],
                r#"{"mekugiTitle":"Restore drafts"}"#
            );
        }
    }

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

    let broken = format!(
        "// {}\nconst n = ;\nawait fs.writeFile('target', String(n));",
        "x".repeat(1500)
    );
    let failure = call_result("exec", json!({"code":broken})).await;
    let pragma = failure["content"][0]["text"]
        .as_str()
        .unwrap()
        .split_once("Recover: ")
        .unwrap()
        .1
        .split_once(" then ")
        .unwrap()
        .0;

    let refused =
        r#"text("retained"); await fs.writeFile("before-cd", "saved"); cd("missing-dir")"#;
    let (_, _, rejected) = post_mcp(
        &client,
        &mcp_url,
        "secret-tok",
        Some(&sid),
        None,
        json!({
            "jsonrpc":"2.0", "id":10, "method":"tools/call",
            "params":{"name":"exec","arguments":{"code":refused}}
        }),
    )
    .await;
    assert_eq!(rejected["result"]["isError"], true);
    let out = rejected["result"]["content"][0]["text"].as_str().unwrap();
    assert!(out.contains("retained") && out.contains("cd:"), "{out}");
    let receipt = super::receipts::load_receipt(&figure_dir, refused, out).unwrap();
    assert!(receipt.contains("before-cd"));

    // A relative move uses this cell's workdir; throwing after cd must not move the session.
    let other_dir = tempfile::Builder::new().suffix("專案 ").tempdir().unwrap();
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
                "name": "exec",
                "arguments": { "code": "cd('.')" , "workdir": other_dir.path() }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(switch_body["result"]["isError"], false);
    let output = switch_body["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(output.contains(&format!("cwd: {}", other_canon.display())));
    let receipt = super::receipts::load_receipt(&figure_dir, "cd('.')", output).unwrap();
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(receipt["items"][0]["type"], "projectSwitch");
    assert_eq!(receipt["items"][0]["to"], json!(other_canon));

    let edit = format!("{pragma}\n@@ 2\n-const n = ;\n+const n = 1;");
    let stale = call_result("exec", json!({"code":edit})).await;
    assert_eq!(stale["isError"], true, "{stale}");
    assert!(
        stale["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("expired recovery target"),
        "{stale}"
    );
    assert!(!other_canon.join("target").exists());
    assert!(!workspace.join("target").exists());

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
                "name": "exec",
                "arguments": { "code": "cd('..'); throw Error('abort')" }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_switch_body["result"]["isError"], true);
    let session = state.sessions.lock().await[&sid].clone();
    assert_eq!(*session.workdir.read().await, other_canon);

    shutdown_all_sessions(&state).await;
    shutdown.cancel();
    let _ = server_task.await;
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_shell_matches_native_catalog() {
    let tmp = TempDir::new().unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let tools = super::nested_tool_definitions("");
    let check = |name: &str, input: &Value, output: &Value| {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        validate_tool_schema(tool.input_schema.as_ref().unwrap(), input).unwrap();
        validate_tool_schema(tool.output_schema.as_ref().unwrap(), output).unwrap();
    };
    let exec = json!({"cmd":"printf 12345678901234567890", "login":false, "max_output_tokens":2});
    let result = shell
        .exec_command(
            CellId::new("launch".into()),
            &exec,
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    check("exec_command", &exec, &result);
    assert_eq!(result["status"], "completed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["truncated"], true);
    let path = result["log_path"].as_str().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let log_dir = std::path::Path::new(path).parent().unwrap();
        assert_eq!(log_dir.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "12345678901234567890"
    );

    let start = json!({"cmd":"printf waited", "tty":true, "background":true, "login":false});
    let job = shell
        .exec_command(
            CellId::new("launch".into()),
            &start,
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    check("exec_command", &start, &job);
    let wait = json!({"session_ids":[job["session_id"]]});
    let result = shell
        .wait_command(
            &CellId::new("later".into()),
            &wait,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    check("wait_command", &wait, &result);
    assert_eq!(result["results"][0]["output"], "waited");

    for input in [
        json!({"cmd":"true","argv":["true"]}),
        json!({"cmd":"true","tty":"false"}),
        json!({"cmd":"true","sandbox_permissions":"require_escalated"}),
        json!({"cmd":"true","unknown":true}),
        json!({"cmd":"true","env":{"N":4}}),
        json!({"cmd":"true","yield_time_ms":1000}),
    ] {
        let tool = tools.iter().find(|t| t.name == "exec_command").unwrap();
        assert!(
            validate_tool_schema(tool.input_schema.as_ref().unwrap(), &input).is_err(),
            "{input}"
        );
        assert!(
            shell
                .exec_command(
                    CellId::new("launch".into()),
                    &input,
                    tmp.path(),
                    CancellationToken::new()
                )
                .await
                .is_err()
        );
    }
    for name in ["exec_command", "wait_command", "request_user_input_async"] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        assert!(
            tool.pauses_cell_deadline,
            "{name} should pause cell deadline"
        );
    }
    assert!(shell.list_processes().await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_workdir_traverses_symlink_before_parent() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("target");
    std::fs::create_dir_all(target.join("build")).unwrap();
    std::os::unix::fs::symlink(target.join("build"), tmp.path().join("link")).unwrap();
    std::fs::write(target.join("marker"), "target").unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let result = shell
        .exec_command(
            CellId::new("launch".into()),
            &json!({"cmd":"cat marker", "workdir":"link/..", "login":false}),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result["output"], "target");
}

#[cfg(unix)]
#[tokio::test]
async fn cell_wait_collects_own_unread_results_and_supports_explicit_rereads() {
    let tmp = TempDir::new().unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let here = CellId::new("here".into());
    let other = CellId::new("other".into());
    let launch = async |cell: &CellId, cmd: &str| {
        let input = json!({"cmd":cmd, "shell":"/bin/sh", "background":true, "login":false});
        shell
            .exec_command(cell.clone(), &input, tmp.path(), CancellationToken::new())
            .await
            .unwrap()["session_id"]
            .as_u64()
            .unwrap()
    };
    let previous = launch(&other, "printf old").await;
    let first = launch(
        &here,
        "while [ ! -f release ]; do sleep .01; done; printf one",
    )
    .await;
    let second = launch(
        &here,
        "while [ ! -f release ]; do sleep .01; done; printf two",
    )
    .await;
    let wait = async |args: Value| {
        shell
            .wait_command(&here, &args, CancellationToken::new())
            .await
    };
    for invalid in [
        json!({"session_ids":[]}),
        json!({"wait_mode":"all"}),
        json!({"yield_time_ms":0}),
        json!({"session_ids":[first,999]}),
        json!({"session_ids":[first,first]}),
    ] {
        assert!(wait(invalid).await.is_err());
    }
    std::fs::write(tmp.path().join("release"), "").unwrap();
    let done = wait(json!({})).await.unwrap();
    assert_eq!(done["wake_reason"], "completed");
    assert_eq!(done["pending"], json!([]));
    let results = done["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    for (result, (id, output)) in results.iter().zip([(first, "one"), (second, "two")]) {
        assert_eq!(result["session_id"], id);
        assert_eq!(result["status"], "completed");
        assert_eq!(result["output"], output);
    }
    assert_eq!(wait(json!({})).await.unwrap()["results"], json!([]));
    let again = wait(json!({"session_ids":[first,second]})).await.unwrap();
    assert_eq!(again["results"], done["results"]);
    let old = wait(json!({"session_ids":[previous]})).await.unwrap();
    assert_eq!(old["results"][0]["output"], "old");
    assert!(shell.list_processes().await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn abandoned_cell_wait_releases_readers_without_consuming_results() {
    let tmp = TempDir::new().unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let cell = CellId::new("launch".into());
    let job = shell
        .exec_command(
            cell.clone(),
            &json!({"cmd":"printf before; while [ ! -f release ]; do sleep .02; done; printf after", "shell":"/bin/sh",
                   "background":true, "login":false}),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let args = json!({});
    {
        let wait = shell.wait_command(&cell, &args, CancellationToken::new());
        tokio::pin!(wait);
        assert!(futures::poll!(&mut wait).is_pending());
    }
    std::fs::write(tmp.path().join("release"), "").unwrap();
    let done = shell
        .wait_command(&cell, &args, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(done["results"][0]["session_id"], job["session_id"]);
    assert_eq!(done["results"][0]["output"], "beforeafter");
}

#[tokio::test]
async fn mcp_shell_cancels_foreground_and_closes_admission_on_shutdown() {
    let tmp = TempDir::new().unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let cancel = CancellationToken::new();
    let input = json!({"cmd":"sleep 30", "login":false});
    let run = shell.exec_command(
        CellId::new("launch".into()),
        &input,
        tmp.path(),
        cancel.clone(),
    );
    tokio::pin!(run);
    let err = tokio::select! {
        res = &mut run => panic!("command exited before cancellation: {res:?}"),
        _ = async { while shell.list_processes().await.is_empty() { tokio::task::yield_now().await; } } => {
            cancel.cancel();
            run.await.unwrap_err()
        }
    };
    assert!(err.contains("cancelled"), "unexpected err: {err}");

    // After shutdown_all, new exec calls are rejected cleanly.
    shell.shutdown_all().await;
    let shutdown_err = shell
        .exec_command(
            CellId::new("launch".into()),
            &json!({ "cmd": "printf hi" }),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(
        shutdown_err.contains("shutting down"),
        "unexpected err: {shutdown_err}"
    );
    assert!(shell.list_processes().await.is_empty());
}

#[test]
fn receipts_emit_native_thread_items_suppress_mutated_reads_and_save_by_key() {
    use super::receipts::CodeModeReceipt;
    use super::receipts::ReceiptRecorder;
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
async fn mcp_shell_lists_and_stops_background_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let shell = super::McpShell::new(std::time::Duration::from_secs(30));
    let res = shell
        .exec_command(
            CellId::new("launch".into()),
            &json!({
                "cmd": "sleep 30",
                "background": true,
            }),
            tmp.path(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let sid = serde_json::from_value::<i32>(res["session_id"].clone()).unwrap();
    let listed = shell.list_processes().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].process_id, sid.to_string());
    assert_eq!(listed[0].command, "sleep 30");

    assert!(shell.stop_process(sid).await);
    assert!(!shell.stop_process(sid).await);
    assert!(shell.list_processes().await.is_empty());
}

#[test]
fn mcp_max_yield_time_stays_below_three_minute_client_timeout() {
    assert_eq!(super::MAX_YIELD_TIME_MS, 120_000);
    const {
        assert!(super::MAX_YIELD_TIME_MS < 180_000);
    }
}

#[tokio::test]
#[allow(clippy::await_holding_invalid_type)]
async fn schedule_wakeup_works_over_mcp() {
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
    assert_eq!(tool_names, vec!["exec", "wait", "schedule_wakeup", "title"]);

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

    shutdown_all_sessions(&state).await;
    shutdown.cancel();
    let _ = server_task.await;
}

#[test]
fn resolve_max_yield_time_ms_defaults_and_clamps() {
    assert_eq!(
        super::resolve_max_yield_time_ms(None),
        super::MAX_YIELD_TIME_MS
    );
    assert_eq!(
        super::resolve_max_yield_time_ms(Some(0)),
        super::MAX_YIELD_TIME_MS
    );
    assert_eq!(super::resolve_max_yield_time_ms(Some(240_000)), 240_000);
    assert_eq!(
        super::resolve_max_yield_time_ms(Some(999_999)),
        super::MAX_CONFIGURABLE_YIELD_TIME_MS
    );
}

#[tokio::test]
async fn sse_roots_list_updates_session_workdir_and_session_owner_binds() {
    let default_dir = TempDir::new().unwrap();
    let session_dir = TempDir::new().unwrap();
    let fig_dir = TempDir::new().unwrap();
    let provider = Arc::new(ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
        std::path::PathBuf::from("/bin/true"),
    ));
    let state = super::create_server_state_with_max_yield(
        provider,
        fig_dir.path().to_path_buf(),
        default_dir.path().to_path_buf(),
        Some("tok".to_string()),
        Some(300_000),
    );
    assert_eq!(state.max_yield_time_ms, 300_000);
    let exec_desc = state.mcp_tools_list["tools"][0]["description"]
        .as_str()
        .unwrap();
    assert!(exec_desc.contains("max 300000 ms"));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let app = build_router(Arc::clone(&state));
    let server_task = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.clone().cancelled_owned())
            .into_future(),
    );

    let client = reqwest::Client::new();
    let base = format!("http://{addr}");
    let mcp_url = format!("{base}/mcp");

    let (status, sid, _) = post_mcp(
        &client,
        &mcp_url,
        "tok",
        None,
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sid = sid.expect("mcp-session-id");

    // Open SSE GET stream; server immediately queues a roots/list request.
    let mut sse_resp = client
        .get(&mcp_url)
        .bearer_auth("tok")
        .header(super::HEADER_MCP_SESSION_ID, &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let chunk = tokio::time::timeout(std::time::Duration::from_secs(3), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let sse_text = String::from_utf8_lossy(&chunk);
    assert!(
        sse_text.contains("\"method\":\"roots/list\""),
        "got {sse_text}"
    );

    // Client responds to roots/list with router cwd + session cwd.
    let default_uri = url::Url::from_directory_path(default_dir.path())
        .unwrap()
        .to_string();
    let session_uri = url::Url::from_directory_path(session_dir.path())
        .unwrap()
        .to_string();
    let resp = client
        .post(&mcp_url)
        .bearer_auth("tok")
        .header(super::HEADER_MCP_SESSION_ID, &sid)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": "roots-1",
            "result": {
                "roots": [
                    { "uri": default_uri },
                    { "uri": session_uri },
                ]
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    let session = state.sessions.lock().await.get(&sid).cloned().unwrap();
    assert_eq!(*session.workdir.read().await, session_dir.path());

    // Bind ACP session owner via POST /sessions/{sid}/owner.
    let bind_resp = client
        .post(format!("{base}/sessions/{sid}/owner"))
        .bearer_auth("tok")
        .json(&json!({ "acpSessionId": "acp-sess-42" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bind_resp.status(), StatusCode::OK);
    assert_eq!(
        session.acp_session_id.lock().await.as_deref(),
        Some("acp-sess-42")
    );

    drop(sse_resp);
    shutdown_all_sessions(&state).await;
    shutdown.cancel();
    let _ = server_task.await;
}
