use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use app_test_support::TestAppServer;
use codex_app_server_protocol::InitializeCapabilities;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ServerRequest;
use codex_code_mode::devbox::Call;
use codex_code_mode::devbox::Reply;
use codex_code_mode::devbox::Request;
use codex_utils_cargo_bin::cargo_bin;
use codex_utils_cargo_bin::write_executable;
use futures::StreamExt;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::AsyncBufReadExt;
use tokio::io::BufReader;
use tokio::process::Command;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::daemon_update_recovery::connect_daemon_client;
use super::daemon_update_recovery::request;
use super::daemon_update_recovery::spawn_server;
use super::mcp_tool::start_mcp_server_with_tools;

const LIMIT: Duration = Duration::from_secs(30);

// Substitute only the Google transport. The request is produced by the
// ordinary app-server, including its real config, hooks, skills and tools.
const PROVIDER: &str = r#"#!/usr/bin/env python3
import json, sys
from pathlib import Path
home = Path(__file__).parent

def send(value):
    print(json.dumps({"result":value}), flush=True)

req = json.loads(sys.stdin.readline())
if req["op"] == "catalog":
    mode = int((home / "mode").read_text())
    (home / "owner").write_text(req["accountId"] or "")
    send({"gemini":{"selectedId":"test-account","accounts":[
          {"id":"test-account","email":"test@example.invalid",
           "fiveHourRemaining":90,"weeklyRemaining":68}]},
          "models":[{"displayName":f"Remote {mode}","description":"current",
                     "mode":mode,"isDefault":True}]})
elif req["op"] == "delete":
    (home / "deleted").write_text(req["cursor"])
    send({})
else:
    (home / "request").write_text(json.dumps(req))
    if (home / "fail").exists():
        sys.exit(2)
    send({"type":"ready"})
    send({"type":"cursor","cursor":'{"cid":"remote","token":"opaque"}'})
    send({"type":"thought","text":"Inspecting "})
    send({"type":"thought","text":"the project"})
    if (home / "block").exists():
        assert sys.stdin.readline() == ""
        sys.exit()
    if (home / "exit-during-tool").exists():
        assert json.loads(sys.stdin.readline()) == {"tool":True}
        send({"type":"text","text":"Recovered after timeout."})
        send({"type":"done"})
        (home / "worker-exited").write_text("1")
        sys.exit(0)
    if (home / "suspend").exists():
        calls = int((home / "suspend").read_text() or "2")
        (home / "suspend").unlink()
        for _ in range(calls):
            assert json.loads(sys.stdin.readline()) == {"tool":True}
            assert json.loads(sys.stdin.readline()) == {"tool":False}
            assert not (home / "deleted").exists()
    if req["files"] and (home / "use-devbox").exists():
        for _ in range(4):
            assert json.loads(sys.stdin.readline()) == {"tool":True}
            assert json.loads(sys.stdin.readline()) == {"tool":False}
    send({"type":"text","text":"Provisional text."})
    send({"type":"revision","previous":"Provisional text.","text":"Project inspected."})
    send({"type":"done"})
"#;

async fn launch(home: &Path) -> Result<TestAppServer> {
    launch_as(home, app_test_support::DEFAULT_CLIENT_NAME).await
}

async fn launch_as(home: &Path, client_name: &str) -> Result<TestAppServer> {
    let runner = home.join("provider");
    write_executable(&runner, PROVIDER)?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home)
        .with_env_overrides(&[
            ("MEKUGI_GEMINI_WEB_RUNNER", runner.to_str()),
            ("OPENAI_API_KEY", None),
            ("CODEX_API_KEY", None),
        ])
        .build()
        .await?;
    let initialized = timeout(
        LIMIT,
        app.initialize_with_client_info(codex_app_server_protocol::ClientInfo {
            name: client_name.into(),
            title: None,
            version: "0.1.0".into(),
        }),
    )
    .await??;
    assert!(
        matches!(
            initialized,
            codex_app_server_protocol::JSONRPCMessage::Response(_)
        ),
        "{initialized:?}"
    );
    Ok(app)
}

async fn rpc(app: &mut TestAppServer, method: &str, params: Value) -> Result<Value> {
    let id = app.send_request(method, Some(params)).await?;
    timeout(LIMIT, app.read_response(id)).await?
}

async fn notification(app: &mut TestAppServer, method: &str) -> Result<Value> {
    timeout(LIMIT, app.read_notification(method)).await?
}

fn captured(home: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&std::fs::read(
        home.join("request"),
    )?)?)
}

async fn send(app: &mut TestAppServer, thread: &str, text: &str) -> Result<()> {
    rpc(
        app,
        "turn/start",
        json!({"threadId":thread,"input":[{"type":"text","text":text}]}),
    )
    .await?;
    let completed = notification(app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    Ok(())
}

// Exercise both shipped listeners. A managed (not stdio) daemon owns the
// actual wake-up queue and publishes its contents over the control API.
#[tokio::test]
async fn turn_bridge_resumes_nested_wait_and_schedules_once_on_the_owning_thread() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    let runner = home.join("provider");
    write_executable(&runner, PROVIDER)?;
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("suspend"), "5")?;
    std::fs::write(home.join("config.toml"), "approval_policy = 'never'\n")?;
    let socket = home.join("control/server.sock");
    std::fs::write(
        home.join(".env"),
        format!("MEKUGI_GEMINI_WEB_RUNNER='{}'\n", runner.display()),
    )?;
    let mut daemon = spawn_server(home, &socket)?;
    let mut client = connect_daemon_client(&socket, InitializeCapabilities::default()).await?;

    let token = Uuid::new_v4().simple().to_string();
    let mut bridge = Command::new(cargo_bin("mekugi-app-server")?)
        .args(["--turn-bridge-listen", "127.0.0.1:0"])
        .env("MEKUGI_TURN_BRIDGE_TOKEN", &token)
        .env("CODEX_HOME", home)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(bridge.stderr.take().unwrap()).lines();
    let addr = timeout(LIMIT, async {
        while let Some(line) = lines.next_line().await? {
            if let Some(addr) = line.strip_prefix("Turn bridge listening on ") {
                return Ok::<_, anyhow::Error>(addr.to_owned());
            }
        }
        anyhow::bail!("bridge exited before listening")
    })
    .await??;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(LIMIT)
        .build()?;
    let post = |route: &str, args: Value| {
        http.post(format!("http://{addr}/{route}"))
            .bearer_auth(&token)
            .header("idempotency-key", Uuid::new_v4().simple().to_string())
            .json(&args)
    };
    let start = request(
        &mut client,
        /*id*/ 2,
        "thread/start",
        json!({"cwd":home, "modelProvider":"gemini-web"}),
    )
    .await?;
    let thread = start["thread"]["id"].as_str().unwrap();
    request(
        &mut client,
        /*id*/ 3,
        "turn/start",
        json!({"threadId":thread, "input":[{"type":"text","text":"Test turn bridge"}]}),
    )
    .await?;
    let mut event = async |method: &str| {
        timeout(LIMIT, async {
            while let Some(frame) = client.next().await {
                if let Message::Text(text) = frame? {
                    let message: Value = serde_json::from_str(&text)?;
                    if message["method"] == method {
                        return Ok::<_, anyhow::Error>(message["params"].clone());
                    }
                }
            }
            anyhow::bail!("control socket closed before {method}")
        })
        .await?
    };
    event("item/reasoning/summaryTextDelta").await?;
    let ticket = ticket(&captured(home)?)?.simple().to_string();
    let exec = |body: &str| {
        post(
            "exec",
            json!({
                "code":format!("// @exec: {{\"receipt\":\"{ticket}\"}}\n{body}"),
                "yield_time_ms":0,
            }),
        )
    };
    let run = exec(
        r#"const cmd = "until test -f release; do sleep 0.02; done; echo wait-released"
const shell = await tools.exec_command({cmd,background:true})
text(await tools.wait_for({session_ids:[shell.session_id],after:"1h"}))"#,
    );
    let yielded: Reply = run
        .try_clone()
        .unwrap()
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(
        run.send()
            .await?
            .error_for_status()?
            .json::<Reply>()
            .await?,
        yielded
    );
    let handle = yielded.yielded.context("expected an owned cell")?;
    let alarm = exec(r#"text(await tools.wait_for({after:"1d", reason:"I'll resume the test."}))"#);
    let receipt: Reply = alarm
        .try_clone()
        .unwrap()
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert!(receipt.success && receipt.yielded.is_some(), "{receipt:?}");
    assert_eq!(
        alarm
            .send()
            .await?
            .error_for_status()?
            .json::<Reply>()
            .await?,
        receipt
    );
    let alarms = event("thread/wakeups/changed").await?;
    assert!(alarms["nextAt"][thread].is_number(), "{alarms}");
    let stop = post(
        "wait",
        json!({"ticket":ticket,"cell_id":receipt.yielded,"terminate":true}),
    )
    .send()
    .await?
    .error_for_status()?
    .json::<Reply>()
    .await?;
    assert!(stop.yielded.is_none(), "{stop:?}");
    let wait = |ms| {
        post(
            "wait",
            json!({"ticket":ticket,"cell_id":handle,"yield_time_ms":ms}),
        )
    };
    let pending: Reply = wait(0).send().await?.error_for_status()?.json().await?;
    assert_eq!(pending.yielded.as_deref(), Some(handle.as_str()));
    std::fs::write(home.join("release"), "")?;
    let complete: Reply = wait(10000).send().await?.error_for_status()?.json().await?;
    assert!(
        complete.success && complete.yielded.is_none() && complete.text.contains("wait-released"),
        "{complete:?}"
    );
    let completed = event("turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed");
    let expired = exec("text(1)").send().await?;
    assert_eq!(expired.status(), reqwest::StatusCode::GONE);
    bridge.kill().await?;
    daemon.kill().await?;
    Ok(())
}

#[tokio::test]
async fn configured_mcp_is_deferred_filtered_and_approved_by_the_native_turn() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    let (url, server) = start_mcp_server_with_tools(
        &["echo_tool", "hidden_tool"],
        /*sensitive_action*/ None,
    )
    .await?;
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("suspend"), "5")?;
    std::fs::write(
        home.join("config.toml"),
        format!(
            r#"
approval_policy = "on-request"
[features]
tool_call_mcp_elicitation = false
[mcp_servers.project]
url = "{url}/mcp"
required = true
enabled_tools = ["echo_tool"]
default_tools_approval_mode = "prompt"
"#,
        ),
    )?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({"cwd":home, "modelProvider":"gemini-web"}),
    )
    .await?;
    let thread = &started["thread"]["id"];
    rpc(
        &mut app,
        "turn/start",
        json!({"threadId":thread, "input":[{"type":"text","text":"Inspect the project."}]}),
    )
    .await?;
    notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let req = captured(home)?;
    let ticket = ticket(&req)?;
    let input = req["input"].to_string();
    assert!(
        input.contains("<tools>") && input.contains("mcp__project"),
        "{input}"
    );
    assert!(!input.contains("echo_tool") && !input.contains(&url));
    let lookup = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"const matches = ALL_TOOLS.filter(t => t.name.startsWith("mcp__project__"))
text(matches.map(t => t.name))
store("echo", matches[0].name)"#
                .into(),
        }
        .invoke(ticket),
    )
    .await??;
    assert!(
        lookup.success && lookup.text.contains(r#"["mcp__project__echo_tool"]"#),
        "{lookup:?}"
    );
    let call = Call::Exec {
        request: fresh_request(),
        input: r#"// @exec: {"yield_time_ms":0}
text(await tools[load("echo")]({message: "via native"}))"#
            .into(),
    };
    let yielded = timeout(LIMIT, call.invoke(ticket)).await??;
    let cell_id = yielded.yielded.context("MCP call must yield")?;
    let request = timeout(LIMIT, app.read_stream_until_request_message()).await??;
    let ServerRequest::ToolRequestUserInput { request_id, params } = request else {
        anyhow::bail!("expected a native approval, got {request:?}");
    };
    assert_eq!(json!(params.thread_id), *thread);
    let wait = |yield_time_ms| Call::Wait {
        request: fresh_request(),
        cell_id: cell_id.clone(),
        yield_time_ms,
        max_tokens: None,
        terminate: false,
    };
    // A pending approval must not consume the transport's deadline.
    let pending = timeout(Duration::from_secs(5), wait(0).invoke(ticket)).await??;
    assert_eq!(pending.yielded.as_deref(), Some(cell_id.as_str()));
    assert!(!pending.text.contains("echo: via native"));
    // A completed independent cell must not wait for the first cell's
    // decision. In particular its result must reach the same live socket.
    let independent = Call::Exec {
        request: fresh_request(),
        input: r#"text("independent result")"#.into(),
    };
    let result = timeout(Duration::from_secs(5), independent.invoke(ticket)).await??;
    assert!(result.success && result.text.contains("independent result"));
    app.send_response(
        request_id,
        json!({"answers":[{"id":params.questions[0].id,"choice":1}]}),
    )
    .await?;
    let reply = timeout(LIMIT, wait(5000).invoke(ticket)).await??;
    assert!(
        reply.success && reply.text.contains("echo: via native"),
        "{reply:?}"
    );
    let turn = notification(&mut app, "turn/completed").await?;
    assert_eq!(turn["turn"]["status"], "completed");
    server.abort();
    let _ = server.await;
    Ok(())
}

#[test_case::test_case(true; "with workspace")]
#[test_case::test_case(false; "without workspace")]
#[tokio::test]
async fn native_provider_round_trip(workspace: bool) -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    if workspace {
        std::fs::write(home.join("use-devbox"), "")?;
    }
    let project = TempDir::new()?;
    let cwd = project.path();
    std::fs::write(cwd.join("AGENTS.md"), "Project convention: small commits.")?;
    std::fs::write(cwd.join("chosen.txt"), "User selected source.")?;
    let skill = cwd.join(".agents/skills/inspect/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap())?;
    std::fs::write(
        &skill,
        "---\nname: inspect\ndescription: Inspect files\n---\nRead individual targets.",
    )?;
    std::fs::write(
        home.join("config.toml"),
        r#"
approval_policy = "never"
model = "gpt-config-default"
model_instructions_file = "base.md"
[features]
hooks = true
[[hooks.SessionStart]]
[[hooks.SessionStart.hooks]]
type = "command"
command = '''echo '{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"Hook supplied convention."}}' '''
"#,
    )?;
    std::fs::write(home.join("base.md"), "CUSTOM MODEL INSTRUCTIONS")?;
    let mut app = launch_as(home, if workspace { "mekugi" } else { "mekugi-webui" }).await?;
    let hooks = rpc(&mut app, "hooks/list", json!({"cwds":[cwd]})).await?;
    let hook = &hooks["data"][0]["hooks"][0];
    let key = hook["key"].as_str().context("configured hook")?;
    rpc(
        &mut app,
        "config/value/write",
        json!({"keyPath":"hooks.state","mergeStrategy":"upsert",
               "value":{(key):{"trusted_hash":hook["currentHash"]}}}),
    )
    .await?;
    for mode in [71, 72] {
        std::fs::write(home.join("mode"), mode.to_string())?;
        let catalog = rpc(
            &mut app,
            "model/list",
            json!({"modelProvider":"gemini-web"}),
        )
        .await?;
        assert_eq!(catalog["gemini"]["selectedId"], "test-account");
        assert_eq!(catalog["data"].as_array().unwrap().len(), 1, "{catalog}");
        assert_eq!(catalog["data"][0]["model"], mode.to_string());
        assert_eq!(catalog["data"][0]["displayName"], format!("Remote {mode}"));
    }
    let mut env = serde_json::to_value(app.auto_env_params()?)?;
    env["cwd"] = json!(cwd);
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd":cwd,"environments":[env],"modelProvider":"gemini-web",
            "model":workspace.then_some("72"),
            "config":{"gemini_web":{"workspace_context":workspace}}
        }),
    )
    .await?;
    let thread = started["thread"]["id"].as_str().unwrap();
    assert_eq!(started["modelProvider"], "gemini-web");
    assert_eq!(started["model"], "72");
    assert_eq!(started["thread"]["capabilities"]["fork"], false);
    let quota = rpc(
        &mut app,
        "account/rateLimits/read",
        json!({"threadId":thread}),
    )
    .await?;
    assert_eq!(quota["rateLimits"]["primary"]["usedPercent"], 10);
    assert_eq!(quota["rateLimits"]["secondary"]["usedPercent"], 32);
    std::fs::write(home.join("mode"), "73")?;
    let catalog = rpc(
        &mut app,
        "model/list",
        json!({"threadId":thread,"geminiAccountId":"not-owner"}),
    )
    .await?;
    assert_eq!(std::fs::read_to_string(home.join("owner"))?, "test-account");
    assert_eq!(catalog["data"][0]["displayName"], "Remote 73");
    std::fs::write(home.join("mode"), "72")?;
    let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let file = "data:text/plain;base64,aGVsbG8=";
    rpc(
        &mut app,
        "turn/start",
        json!({"threadId":thread, "input":[
            {"type":"file","name":"note.txt","url":file},
            {"type":"text","text":"call-directly @chosen.txt $inspect"},
            {"type":"skill","name":"inspect","path":skill},
            {"type":"image","url":image}
        ]}),
    )
    .await?;
    let summary = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    assert_eq!(summary["delta"], "Inspecting ");
    let req = captured(home)?;
    assert_eq!(req["files"], json!([["note.txt", file]]));
    assert!(req.get("instructions").is_none());
    assert_eq!(req["cursor"], Value::Null);
    let input = req["input"].to_string();
    assert_eq!(req["model"], "72");
    assert_eq!(input.matches("<follow_up_actions>").count(), 1, "{input}");
    assert!(!input.contains("CUSTOM MODEL INSTRUCTIONS"), "{input}");
    assert!(!input.contains("<permissions instructions>"), "{input}");
    assert!(input.contains("data:image/"), "{input}");
    assert!(input.contains("User selected source."), "{input}");
    assert!(input.contains("Read individual targets."), "{input}");
    assert_eq!(input.contains("Project convention:"), workspace, "{input}");
    assert_eq!(
        input.contains("Hook supplied convention."),
        workspace,
        "{input}"
    );
    assert_eq!(input.contains("environment_facts"), workspace, "{input}");
    let ticket = if workspace {
        Some(exercise_devbox(&mut app, thread, cwd, &req).await?)
    } else {
        assert!(!input.contains("// @exec:"), "{input}");
        None
    };
    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    send(&mut app, thread, "second request").await?;
    let follow_up = captured(home)?;
    assert!(follow_up["input"].to_string().contains("second request"));
    assert_eq!(
        follow_up["input"]
            .to_string()
            .matches("<follow_up_actions>")
            .count(),
        1
    );
    assert!(!follow_up["input"].to_string().contains("call-directly"));
    assert!(
        !follow_up["input"]
            .to_string()
            .contains("Project convention:")
    );
    assert!(
        !follow_up["input"]
            .to_string()
            .contains("Project inspected."),
        "{follow_up}"
    );
    assert_eq!(follow_up["accountId"], "test-account");
    assert_eq!(follow_up["cursor"], r#"{"cid":"remote","token":"opaque"}"#);
    app.shutdown_gracefully().await?;
    let mut app = launch(home).await?;
    let retained = rpc(
        &mut app,
        "thread/read",
        json!({"threadId":thread,"includeTurns":true}),
    )
    .await?;
    let first = retained["thread"]["turns"][0]["items"].to_string();
    assert!(!first.contains("Provisional text."), "{first}");
    for expected in ["Inspecting the project", "Project inspected."] {
        assert!(first.contains(expected), "missing {expected}: {first}");
    }
    if let Some(ticket) = ticket {
        assert_eq!(retained["thread"]["name"], "Inspect project");
        assert!(!first.contains(&ticket.simple().to_string()));
        for expected in ["commandExecution", "pwd", "ls -a"] {
            assert!(first.contains(expected), "missing {expected}: {first}");
        }
    }
    let resumed = rpc(
        &mut app,
        "thread/resume",
        json!({"threadId":thread,"environments":[env]}),
    )
    .await?;
    assert_eq!(resumed["modelProvider"], "gemini-web");
    let revert = json!({"threadId":thread,"beforeTurnId":completed["turn"]["id"]});
    for (method, params) in [
        ("thread/revert", revert.clone()),
        ("thread/revert/preview", revert),
        ("thread/fork", json!({"threadId":thread})),
        (
            "thread/sample",
            json!({"threadId":thread,"expectedTurnId":completed["turn"]["id"],"prompt":"test"}),
        ),
        (
            "thread/fork",
            json!({"threadId":thread,"attachToSource":true}),
        ),
    ] {
        let id = app.send_request(method, Some(params)).await?;
        let error = timeout(
            LIMIT,
            app.read_stream_until_error_message(RequestId::Integer(id)),
        )
        .await??;
        assert_eq!(error.error.code, -32600, "{method}: {error:?}");
        assert!(
            error
                .error
                .message
                .starts_with("Provider does not support "),
            "{method}: {error:?}"
        );
    }
    send(&mut app, thread, "cold request").await?;
    let cold = captured(home)?;
    assert_eq!(cold["cursor"], follow_up["cursor"]);
    assert!(!cold["input"].to_string().contains("call-directly"));
    assert!(!cold["input"].to_string().contains("Project convention:"));
    assert!(
        !cold["input"]
            .to_string()
            .contains("Hook supplied convention."),
        "{cold}"
    );
    std::fs::write(cwd.join("reload.txt"), "Explicitly reloaded content.")?;
    rpc(
        &mut app,
        "thread/compact/start",
        json!({"threadId":thread,"contextResetRequestId":"rotate","reload":{"sources":["@reload.txt"]}}),
    )
    .await?;
    let _ = notification(&mut app, "thread/contextReset").await?;
    let reset = notification(&mut app, "thread/contextReset").await?;
    assert_eq!(reset["status"], "completed", "{reset}");
    assert_eq!(
        std::fs::read_to_string(home.join("deleted"))?,
        cold["cursor"]
    );
    let _ = notification(&mut app, "turn/completed").await?;
    send(&mut app, thread, "after reset").await?;
    let reset = captured(home)?;
    assert_eq!(reset["cursor"], Value::Null);
    assert_eq!(
        reset["input"].to_string().contains("Project convention:"),
        workspace
    );
    assert_eq!(reset["input"].to_string().contains("// @exec:"), workspace);
    assert!(reset["input"].to_string().contains("after reset"));
    assert!(!reset["input"].to_string().contains("Project inspected."));
    assert!(
        reset["input"]
            .to_string()
            .contains("Explicitly reloaded content."),
        "{reset}"
    );
    assert_eq!(
        reset["input"]
            .to_string()
            .contains("Hook supplied convention."),
        workspace
    );
    std::fs::write(cwd.join("reload.txt"), "Freshly read on rollover.")?;
    rpc(
        &mut app,
        "thread/compact/start",
        json!({"threadId":thread,"contextResetRequestId":"reuse"}),
    )
    .await?;
    let _ = notification(&mut app, "turn/completed").await?;
    send(&mut app, thread, "after second reset").await?;
    let reused = captured(home)?;
    assert_eq!(reused["cursor"], Value::Null);
    let text = reused["input"].to_string();
    assert!(text.contains("Freshly read on rollover."), "{text}");
    assert!(!text.contains("Explicitly reloaded content."));

    std::fs::write(home.join("block"), "")?;
    let waiting = rpc(
        &mut app,
        "turn/start",
        json!({"threadId":thread,
        "input":[{"type":"text","text":"wait for cancellation"}]}),
    )
    .await?;
    loop {
        let summary = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
        if summary["turnId"] == waiting["turn"]["id"] {
            break;
        }
    }
    rpc(
        &mut app,
        "turn/interrupt",
        json!({"threadId":thread,"turnId":waiting["turn"]["id"]}),
    )
    .await?;
    let interrupted = notification(&mut app, "turn/completed").await?;
    assert_eq!(interrupted["turn"]["status"], "interrupted");
    std::fs::rename(home.join("block"), home.join("fail"))?;
    rpc(
        &mut app,
        "turn/start",
        json!({"threadId":thread,
        "input":[{"type":"text","text":"worker failure"}]}),
    )
    .await?;
    let failed = notification(&mut app, "turn/completed").await?;
    assert_eq!(failed["turn"]["status"], "failed", "{failed}");
    std::fs::remove_file(home.join("fail"))?;
    send(&mut app, thread, "try again").await?;
    let recovered = captured(home)?;
    assert!(recovered["input"].to_string().contains("try again"));
    assert!(!recovered["input"].to_string().contains("worker failure"));
    std::fs::remove_file(home.join("deleted"))?;
    rpc(&mut app, "thread/delete", json!({"threadId":thread})).await?;
    assert_eq!(
        std::fs::read_to_string(home.join("deleted"))?,
        recovered["cursor"]
    );
    Ok(())
}

// The native queue holds steers until the Google exchange can receive
// input. Crossing the token limit must not delete a suspended conversation.
#[test_case::test_case(false; "same cursor")]
#[test_case::test_case(true; "roll over after tool")]
#[tokio::test]
async fn steer_during_exchange(rollover: bool) -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    let config = if rollover {
        "model_auto_compact_token_limit = 8192\n"
    } else {
        ""
    };
    std::fs::write(
        home.join("config.toml"),
        format!("{config}tool_output_token_limit = 8000\n[features]\ninstant_interrupt = false\n"),
    )?;
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("suspend"), "")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd":home, "modelProvider":"gemini-web"
        }),
    )
    .await?;
    let thread = &started["thread"]["id"];
    let turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId":thread, "input":[{"type":"text","text":"use Devbox"}]
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket = ticket(&captured(home)?)?;
    rpc(
        &mut app,
        "turn/steer",
        json!({
            "threadId":thread, "expectedTurnId":turn["turn"]["id"],
            "input":[{"type":"text","text":"accepted steer"}]
        }),
    )
    .await?;
    for _ in 0..2 {
        let result = timeout(
            LIMIT,
            Call::Exec {
                request: fresh_request(),
                input: r#"text("unchanged-".repeat(2000))"#.into(),
            }
            .invoke(ticket),
        )
        .await??;
        assert!(
            result.text.contains(&"unchanged-".repeat(2000)),
            "{result:?}"
        );
    }
    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    let next = captured(home)?;
    assert!(
        next["input"].to_string().contains("accepted steer"),
        "{next}"
    );
    assert_eq!(next["cursor"].is_null(), rollover, "{next}");
    assert_eq!(home.join("deleted").exists(), rollover);
    Ok(())
}

fn fresh_request() -> Request {
    Request::new(
        Uuid::new_v4(),
        b"fixture",
        std::time::SystemTime::now() + LIMIT,
    )
}

fn ticket(req: &Value) -> Result<Uuid> {
    let pragma = req["input"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .flat_map(str::lines)
        .find_map(|line| line.strip_prefix("// @exec: "))
        .context("no Devbox frame")?;
    Ok(Uuid::parse_str(
        serde_json::from_str::<Value>(pragma)?["receipt"]
            .as_str()
            .unwrap(),
    )?)
}

async fn exercise_devbox(
    app: &mut TestAppServer,
    thread: &str,
    cwd: &Path,
    req: &Value,
) -> Result<Uuid> {
    let input = req["input"].to_string();
    assert!(input.find("// @exec:").context("ticket")? < input.find("call-directly").unwrap());
    let ticket = ticket(req)?;
    let id = app
        .send_request(
            "turn/start",
            Some(json!({
                "threadId":thread,"input":[{"type":"text","text":"overlap"}]
            })),
        )
        .await?;
    timeout(
        LIMIT,
        app.read_stream_until_error_message(RequestId::Integer(id)),
    )
    .await??;
    let reply = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"await tools.title("Inspect project")
text(await tools.exec_command("pwd"))"#
                .into(),
        }
        .invoke(ticket),
    )
    .await??;
    assert!(
        reply.success && reply.text.contains(cwd.to_str().unwrap()),
        "{}",
        reply.text
    );
    let renamed = notification(app, "thread/name/updated").await?;
    assert_eq!(renamed["threadId"], thread);
    assert_eq!(renamed["threadName"], "Inspect project");
    let reply = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"text(await tools.exec_command({cmd:"ls -a"}))"#.into(),
        }
        .invoke(ticket),
    )
    .await??;
    assert!(
        reply.success && reply.text.contains("AGENTS.md"),
        "{}",
        reply.text
    );
    let reply = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"// @exec: {"yield_time_ms":0}
await tools.exec_command({cmd: "until test -f release; do sleep 0.02; done"})
text("released")"#
                .into(),
        }
        .invoke(ticket),
    )
    .await??;
    let cell_id = reply.yielded.context("expected a native cell ID")?;
    std::fs::write(cwd.join("release"), "")?;
    let reply = timeout(
        LIMIT,
        Call::Wait {
            request: fresh_request(),
            cell_id,
            yield_time_ms: 5000,
            max_tokens: None,
            terminate: false,
        }
        .invoke(ticket),
    )
    .await??;
    assert!(
        reply.success && reply.text.contains("released"),
        "{reply:?}"
    );
    Ok(ticket)
}

#[tokio::test]
async fn gemini_web_context_window_allows_up_to_one_million() -> Result<()> {
    let home = TempDir::new()?;
    std::fs::write(
        home.path().join("config.toml"),
        "model_context_window = 320000\n",
    )?;
    std::fs::write(home.path().join("mode"), "72")?;
    let project = TempDir::new()?;
    let mut app = launch(home.path()).await?;

    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": project.path(),
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread_id = started["thread"]["id"]
        .as_str()
        .context("thread id")?
        .to_string();

    let budget = rpc(
        &mut app,
        "thread/context/read",
        json!({"threadId":thread_id}),
    )
    .await?;
    assert_eq!(budget["contextWindow"], 304_000);
    assert_eq!(budget["autoCompactLimit"], 288_000);

    // 1M succeeds for Gemini Web.
    rpc(
        &mut app,
        "thread/settings/update",
        json!({
            "threadId": thread_id,
            "modelContextWindow": 1_000_000,
        }),
    )
    .await?;
    let applied = notification(&mut app, "thread/settings/updated").await?;
    assert_eq!(
        applied["threadSettings"]["modelContextWindow"],
        json!(1_000_000)
    );
    let usage = notification(&mut app, "thread/tokenUsage/updated").await?;
    assert_eq!(usage["tokenUsage"]["modelContextWindow"], json!(950_000));

    // Exceeding 1M is rejected.
    let err_id = app
        .send_request(
            "thread/settings/update",
            Some(json!({
                "threadId": thread_id,
                "modelContextWindow": 1_000_001,
            })),
        )
        .await?;
    let err = timeout(
        Duration::from_secs(15),
        app.read_stream_until_error_message(codex_app_server_protocol::RequestId::Integer(err_id)),
    )
    .await??;
    assert_eq!(err.error.code, -32600);

    // Clearing the override returns to the configured window, not the catalog ceiling.
    rpc(
        &mut app,
        "thread/settings/update",
        json!({"threadId":thread_id,"modelContextWindow":null}),
    )
    .await?;
    let usage = notification(&mut app, "thread/tokenUsage/updated").await?;
    assert_eq!(usage["tokenUsage"]["modelContextWindow"], 304_000);
    Ok(())
}

#[tokio::test]
async fn gemini_web_resumes_usage_and_rolls_over_at_the_configured_limit() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    let project = TempDir::new()?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({"cwd":project.path(),"modelProvider":"gemini-web"}),
    )
    .await?;
    let thread = started["thread"]["id"].as_str().context("thread id")?;
    send(&mut app, thread, &"large input ".repeat(8000)).await?;
    let before = rpc(&mut app, "thread/context/read", json!({"threadId":thread})).await?;
    assert!(before["usedTokens"].as_i64().context("usage")? > 16_000);
    assert!(!home.join("deleted").exists());
    app.shutdown_gracefully().await?;

    // The saved estimate is still useful; the old window is not a thread override.
    std::fs::write(
        home.join("config.toml"),
        "model_context_window = 320000\nmodel_auto_compact_token_limit = 16000\n",
    )?;
    let mut app = launch(home).await?;
    let resumed = rpc(&mut app, "thread/resume", json!({"threadId":thread})).await?;
    let replay = notification(&mut app, "thread/tokenUsage/updated").await?;
    assert_eq!(resumed["thread"]["contextWindow"], 304_000);
    assert_eq!(replay["tokenUsage"]["modelContextWindow"], 304_000);
    assert_eq!(
        replay["tokenUsage"]["last"]["totalTokens"],
        before["usedTokens"]
    );

    send(&mut app, thread, "after automatic reset").await?;
    let next = captured(home)?;
    assert!(home.join("deleted").exists());
    assert_eq!(next["cursor"], Value::Null);
    assert!(next["input"].to_string().contains("after automatic reset"));
    let after = rpc(&mut app, "thread/context/read", json!({"threadId":thread})).await?;
    assert_eq!(after["contextWindow"], 304_000);
    assert_eq!(after["autoCompactLimit"], 16_000);
    assert_eq!(after["estimated"], true);
    assert!(after["usedTokens"].as_i64().context("reset usage")? < 16_000);
    Ok(())
}

#[tokio::test]
async fn steer_preempts_exchange_and_rotates_devbox_ticket() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("block"), "")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = &started["thread"]["id"];
    let turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId": thread,
            "input": [{"type": "text", "text": "initial turn"}],
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket1 = ticket(&captured(home)?)?;

    std::fs::remove_file(home.join("block"))?;
    std::fs::write(home.join("suspend"), "")?;
    rpc(
        &mut app,
        "turn/steer",
        json!({
            "threadId": thread,
            "expectedTurnId": turn["turn"]["id"],
            "input": [{"type": "text", "text": "What are you checking?"}],
        }),
    )
    .await?;

    // Wait for the steered exchange to start and replace the captured request.
    let deadline = tokio::time::Instant::now() + LIMIT;
    let next = loop {
        let req = captured(home)?;
        if req["input"].to_string().contains("What are you checking?") {
            break req;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for steered request: {req}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let ticket2 = ticket(&next)?;
    assert_ne!(
        ticket2, ticket1,
        "steered exchange must rotate Devbox ticket"
    );

    let stale = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"text("stale")"#.into(),
        }
        .invoke(ticket1),
    )
    .await?;
    assert!(stale.is_err(), "stale ticket should be retired: {stale:?}");

    // The provider stays suspended until the second call. The user must
    // receive the reply while the original turn is still running.
    let reply = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"text((await tools.send_message_to_user_async("I'm checking the build.")).accepted)"#.into(),
        }
        .invoke(ticket2),
    )
    .await??;
    assert!(reply.text.contains("true"), "{reply:?}");
    let message = timeout(LIMIT, async {
        loop {
            let event = app.read_notification::<Value>("item/completed").await?;
            if event["item"]["type"] == "agentMessage" {
                break Ok::<_, anyhow::Error>(event);
            }
        }
    })
    .await??;
    assert_eq!(message["turnId"], turn["turn"]["id"]);
    assert_eq!(message["item"]["delivery"], "async");
    assert_eq!(message["item"]["text"], "I'm checking the build.");

    let result = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"text("steered-ok")"#.into(),
        }
        .invoke(ticket2),
    )
    .await??;
    assert!(result.text.contains("steered-ok"), "{result:?}");

    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    Ok(())
}

#[tokio::test]
async fn steer_preempts_exchange_and_reports_active_cells_and_processes() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("suspend"), "2")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = &started["thread"]["id"];
    let turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId": thread,
            "input": [{"type": "text", "text": "initial turn"}],
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket1 = ticket(&captured(home)?)?;

    // Launch a long-running shell command that yields an active cell and process.
    let exec_result = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"// @exec: {"yield_time_ms":500}
await tools.exec_command({ cmd: "sleep 60" });"#
                .into(),
        }
        .invoke(ticket1),
    )
    .await??;
    let cell_id = exec_result
        .yielded
        .clone()
        .expect("long-running command should yield a live cell");

    // Wait until the spawned process is registered in unified_exec before steering.
    let register_deadline = tokio::time::Instant::now() + LIMIT;
    loop {
        let listed = rpc(
            &mut app,
            "thread/backgroundTerminals/list",
            json!({ "threadId": thread }),
        )
        .await?;
        if listed.to_string().contains("sleep 60") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < register_deadline,
            "timed out waiting for sleep 60 to register: {listed}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    std::fs::write(home.join("suspend"), "1")?;
    rpc(
        &mut app,
        "turn/steer",
        json!({
            "threadId": thread,
            "expectedTurnId": turn["turn"]["id"],
            "input": [{"type": "text", "text": "preempting steer"}],
        }),
    )
    .await?;

    let deadline = tokio::time::Instant::now() + LIMIT;
    let next = loop {
        let req = captured(home)?;
        if req["input"].to_string().contains("preempting steer") {
            break req;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for steered request: {req}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let next_input = next["input"].to_string();
    assert!(
        next_input.contains(&format!("Active cells: {cell_id}")),
        "steered devbox context should list active cell {cell_id}: {next_input}"
    );
    assert!(
        next_input.contains("Active processes:") && next_input.contains("sleep 60"),
        "steered devbox context should list active process: {next_input}"
    );

    let ticket2 = ticket(&next)?;
    let terminated = timeout(
        LIMIT,
        Call::Wait {
            request: fresh_request(),
            cell_id,
            yield_time_ms: 5_000,
            max_tokens: None,
            terminate: true,
        }
        .invoke(ticket2),
    )
    .await??;
    assert!(
        terminated.text.contains("terminated") || terminated.success,
        "should be able to terminate prior cell with rotated ticket: {terminated:?}"
    );

    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    Ok(())
}

#[test_case::test_case(false; "lost reply")]
#[test_case::test_case(true; "turn interrupted")]
#[tokio::test]
async fn turn_bridge_does_not_repeat_interrupted_effects(interrupt: bool) -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("suspend"), "")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = &started["thread"]["id"];
    let turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId": thread,
            "input": [{"type": "text", "text": "disconnect mid-tool"}],
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket = ticket(&captured(home)?)?;

    let request = fresh_request();
    let run = || {
        Call::Exec {
            request,
            input: r#"const result = await tools.exec_command({
            cmd: "echo started >> calls; until test -f release; do sleep 0.02; done; echo finished",
            timeout_ms: 15000
        })
        text(result.output)"#
                .into(),
        }
        .invoke(ticket)
    };
    let mut running = Box::pin(run());
    tokio::select! {
        result = &mut running => anyhow::bail!("command did not block: {result:?}"),
        started = timeout(LIMIT, async {
            while notification(&mut app, "item/started").await?["item"]["type"] != "commandExecution" {}
            Ok::<_,anyhow::Error>(())
        }) => started??,
    }
    if interrupt {
        rpc(
            &mut app,
            "turn/interrupt",
            json!({"threadId":thread,"turnId":turn["turn"]["id"]}),
        )
        .await?;
        let interrupted = notification(&mut app, "turn/completed").await?;
        assert_eq!(interrupted["turn"]["status"], "interrupted");
        assert!(
            !timeout(LIMIT, running)
                .await?
                .is_ok_and(|reply| reply.success)
        );
        assert!(timeout(LIMIT, run()).await?.is_err());
        return Ok(());
    }

    // Disconnect while the operation is in flight. Even when writing the
    // first reply fails, resubmitting its ID must not run the command twice.
    drop(running);
    std::fs::write(home.join("release"), "")?;
    let retried = timeout(LIMIT, run()).await??;
    assert!(
        retried.success && retried.text.contains("finished"),
        "{retried:?}"
    );
    assert_eq!(std::fs::read_to_string(home.join("calls"))?, "started\n");

    // Once the native tool completes, BrokenPipe on the disconnected responder
    // must not abort the turn or close the TurnSocket.
    let recovered = timeout(
        LIMIT,
        Call::Exec {
            request: fresh_request(),
            input: r#"text("recovered-after-disconnect")"#.into(),
        }
        .invoke(ticket),
    )
    .await??;
    assert!(
        recovered.text.contains("recovered-after-disconnect"),
        "{recovered:?}"
    );

    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    Ok(())
}

#[tokio::test]
async fn gemini_web_context_usage_and_prompt_hygiene() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    let project = TempDir::new()?;
    let cwd = project.path();
    let inspect_skill = cwd.join(".agents/skills/inspect/SKILL.md");
    std::fs::create_dir_all(inspect_skill.parent().unwrap())?;
    std::fs::write(
        &inspect_skill,
        "---\nname: inspect\ndescription: Inspect files\n---\nRead individual targets.",
    )?;
    let hook_file = home.join("hook-text.txt");
    std::fs::write(&hook_file, "Hook standing rule v1.")?;
    let hook_script = home.join("session-start.sh");
    write_executable(
        &hook_script,
        &format!(
            r##"#!/usr/bin/env sh
text=$(cat '{}')
printf '{{"hookSpecificOutput":{{"hookEventName":"SessionStart","additionalContext":"%s"}}}}
' "$text"
"##,
            hook_file.display()
        ),
    )?;
    std::fs::write(
        home.join("config.toml"),
        format!(
            r#"
approval_policy = "on-request"
[features]
hooks = true
[[hooks.SessionStart]]
[[hooks.SessionStart.hooks]]
type = "command"
command = "{}"
"#,
            hook_script.display()
        ),
    )?;
    let mut app = launch(home).await?;
    let hooks = rpc(&mut app, "hooks/list", json!({"cwds":[cwd]})).await?;
    let hook = &hooks["data"][0]["hooks"][0];
    let key = hook["key"].as_str().context("configured hook")?;
    rpc(
        &mut app,
        "config/value/write",
        json!({"keyPath":"hooks.state","mergeStrategy":"upsert",
               "value":{(key):{"trusted_hash":hook["currentHash"]}}}),
    )
    .await?;
    let mut env = serde_json::to_value(app.auto_env_params()?)?;
    env["cwd"] = json!(cwd);
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": cwd,
            "environments": [env],
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = started["thread"]["id"].as_str().context("thread id")?;

    async fn run_turn_and_read_usage(
        app: &mut TestAppServer,
        thread: &str,
        text: &str,
    ) -> Result<Value> {
        let started = rpc(
            app,
            "turn/start",
            json!({"threadId":thread,"input":[{"type":"text","text":text}]}),
        )
        .await?;
        let turn_id = started["turn"]["id"]
            .as_str()
            .context("turn id")?
            .to_string();
        let usage = loop {
            let candidate = notification(app, "thread/tokenUsage/updated").await?;
            if candidate["turnId"] == json!(turn_id)
                && candidate["tokenUsage"]["last"]["totalTokens"]
                    .as_i64()
                    .is_some_and(|n| n > 0)
            {
                break candidate;
            }
        };
        let completed = notification(app, "turn/completed").await?;
        assert_eq!(completed["turn"]["status"], "completed", "{completed}");
        Ok(usage)
    }

    // No window override: use Codex's default and report only estimated usage.
    let usage1 = run_turn_and_read_usage(&mut app, thread, "first gemini turn").await?;
    let req1 = captured(home)?;
    let input1 = req1["input"].to_string();
    assert!(!input1.contains("<follow_up_actions>"), "{input1}");
    assert!(!input1.contains("<permissions instructions>"), "{input1}");
    assert!(req1["input"].as_array().unwrap().iter().any(|item|
        item["role"] == "developer" && item["content"][0]["text"] == "<hook name=\"session-start.sh\" event=\"SessionStart\">\nHook standing rule v1.\n</hook>"
    ), "{input1}");
    assert_eq!(usage1["tokenUsage"]["modelContextWindow"], json!(258_400));
    assert_eq!(usage1["tokenUsage"]["contextEstimated"], json!(true));
    assert_eq!(usage1["tokenUsage"]["usageUnavailable"], json!(true));
    assert!(usage1["tokenUsage"]["outputTokensPerSecond"].is_null());
    let tokens1 = usage1["tokenUsage"]["last"]["totalTokens"]
        .as_i64()
        .context("turn 1 totalTokens")?;
    assert!(tokens1 > 0, "{usage1}");

    // Turn 2: estimated context usage grows with conversation history.
    let usage2 = run_turn_and_read_usage(
        &mut app,
        thread,
        "second turn with enough extra text to raise the local token estimate clearly beyond turn one",
    )
    .await?;
    let tokens2 = usage2["tokenUsage"]["last"]["totalTokens"]
        .as_i64()
        .context("turn 2 totalTokens")?;
    assert!(tokens2 > tokens1, "expected growth: {tokens2} <= {tokens1}");
    assert_eq!(usage2["tokenUsage"]["modelContextWindow"], json!(258_400));
    assert_eq!(usage2["tokenUsage"]["contextEstimated"], json!(true));
    assert!(usage2["tokenUsage"]["outputTokensPerSecond"].is_null());

    // Cold resume with unchanged hook output: do not resend identical hook guidance.
    app.shutdown_gracefully().await?;
    let mut app = launch(home).await?;
    rpc(
        &mut app,
        "thread/resume",
        json!({"threadId":thread,"environments":[env]}),
    )
    .await?;
    send(&mut app, thread, "cold unchanged hook").await?;
    let cold_unchanged = captured(home)?;
    assert!(
        !cold_unchanged["input"]
            .to_string()
            .contains("Hook standing rule v1."),
        "{cold_unchanged}"
    );

    // Cold resume with changed hook output: forward the new hook guidance.
    std::fs::write(&hook_file, "Hook standing rule v2.")?;
    app.shutdown_gracefully().await?;
    let mut app = launch(home).await?;
    rpc(
        &mut app,
        "thread/resume",
        json!({"threadId":thread,"environments":[env]}),
    )
    .await?;
    send(&mut app, thread, "cold changed hook").await?;
    let cold_changed = captured(home)?;
    assert!(
        cold_changed["input"]
            .to_string()
            .contains("Hook standing rule v2."),
        "{cold_changed}"
    );

    // Reverting a hook is a change even if its value appeared earlier.
    std::fs::write(&hook_file, "Hook standing rule v1.")?;
    app.shutdown_gracefully().await?;
    let mut app = launch(home).await?;
    rpc(
        &mut app,
        "thread/resume",
        json!({"threadId":thread,"environments":[env]}),
    )
    .await?;
    send(&mut app, thread, "cold reverted hook").await?;
    assert!(
        captured(home)?["input"]
            .to_string()
            .contains("Hook standing rule v1.")
    );

    std::fs::write(cwd.join("reload.txt"), "Retained through catalog refresh.")?;
    // Idle reset followed by a new skill on disk before the next turn:
    // send ONE current skills catalog (no stale catalog + diff), no permissions block,
    // full current hook guidance on the new remote chat, and post-reset usage grows on turn.
    let compact = rpc(
        &mut app,
        "thread/compact/start",
        json!({"threadId":thread,"contextResetRequestId":"hygiene-reset","reload":{"sources":["@reload.txt"]}}),
    )
    .await?;
    let compact_turn_id = compact["turn"]["id"].as_str().map(str::to_owned);
    let reset_usage = loop {
        let candidate = notification(&mut app, "thread/tokenUsage/updated").await?;
        if compact_turn_id
            .as_deref()
            .is_none_or(|id| candidate["turnId"] == json!(id))
            && candidate["tokenUsage"]["last"]["totalTokens"]
                .as_i64()
                .is_some_and(|n| n > 0)
        {
            break candidate;
        }
    };
    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    let reset_tokens = reset_usage["tokenUsage"]["last"]["totalTokens"]
        .as_i64()
        .context("reset totalTokens")?;
    assert_eq!(
        reset_usage["tokenUsage"]["modelContextWindow"],
        json!(258_400)
    );

    let extra_skill = cwd.join(".agents/skills/extra/SKILL.md");
    std::fs::create_dir_all(extra_skill.parent().unwrap())?;
    std::fs::write(
        &extra_skill,
        "---\nname: extra\ndescription: Extra skill added after reset\n---\nRun extra check.",
    )?;

    rpc(
        &mut app,
        "turn/start",
        json!({"threadId":thread,"input":[{"type":"text","text":"first prompt after idle reset with enough words to grow context beyond the reset snapshot"}]}),
    )
    .await?;
    let after_reset_usage = loop {
        let candidate = notification(&mut app, "thread/tokenUsage/updated").await?;
        if candidate["tokenUsage"]["last"]["totalTokens"]
            .as_i64()
            .is_some_and(|n| n > reset_tokens)
        {
            break candidate;
        }
    };
    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    let reset_req = captured(home)?;
    let reset_input = reset_req["input"].to_string();
    assert_eq!(reset_req["cursor"], Value::Null);
    assert!(
        !reset_input.contains("<permissions instructions>"),
        "{reset_input}"
    );
    assert!(
        reset_input.contains("Hook standing rule v1."),
        "{reset_input}"
    );
    assert_eq!(
        reset_input.matches("<skills_instructions>").count(),
        1,
        "expected a single current skills catalog after reset: {reset_input}"
    );
    assert_eq!(
        reset_input
            .matches("Retained through catalog refresh.")
            .count(),
        1
    );
    assert!(reset_input.contains("- inspect:"), "{reset_input}");
    assert!(reset_input.contains("- extra:"), "{reset_input}");
    assert_eq!(
        after_reset_usage["tokenUsage"]["modelContextWindow"],
        json!(258_400)
    );
    assert_eq!(
        after_reset_usage["tokenUsage"]["contextEstimated"],
        json!(true)
    );
    assert!(after_reset_usage["tokenUsage"]["outputTokensPerSecond"].is_null());

    app.shutdown_gracefully().await?;
    Ok(())
}

#[tokio::test]
async fn devbox_timeout_after_worker_exit_drains_buffered_reply() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("exit-during-tool"), "")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = &started["thread"]["id"];
    let _turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId": thread,
            "input": [{"type": "text", "text": "worker exits mid-tool"}],
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket = ticket(&captured(home)?)?;

    let mut running = Box::pin(
        Call::Exec {
            request: fresh_request(),
            input: r#"const result = await tools.exec_command({
            cmd: "until test -f release; do sleep 0.02; done; echo finished",
            timeout_ms: 15000
        })
        text(result.output)"#
                .into(),
        }
        .invoke(ticket),
    );
    tokio::select! {
        result = &mut running => anyhow::bail!("command did not block: {result:?}"),
        started = timeout(LIMIT, async {
            while notification(&mut app, "item/started").await?["item"]["type"] != "commandExecution" {}
            Ok::<_, anyhow::Error>(())
        }) => started??,
    }
    timeout(LIMIT, async {
        while !home.join("worker-exited").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    // Simulate turn_bridge timing out after the worker already buffered its
    // final reply and exited. Resuming must not fail with BrokenPipe.
    drop(running);
    std::fs::write(home.join("release"), "")?;

    let mut final_text = String::new();
    let completed = timeout(LIMIT, async {
        loop {
            let msg = app
                .read_stream_until_matching_notification(
                    "agentMessage delta or turn completed",
                    |n| {
                        matches!(
                            n.method.as_str(),
                            "item/agentMessage/delta" | "turn/completed"
                        )
                    },
                )
                .await?;
            match msg.method.as_str() {
                "item/agentMessage/delta" => {
                    if let Some(params) = msg.params
                        && let Some(delta) = params["delta"].as_str()
                    {
                        final_text.push_str(delta);
                    }
                }
                "turn/completed" => {
                    break Ok::<_, anyhow::Error>(msg.params.unwrap_or(Value::Null));
                }
                _ => {}
            }
        }
    })
    .await??;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");
    assert_eq!(final_text, "Recovered after timeout.");
    Ok(())
}

#[tokio::test]
async fn inter_session_agent_message_is_delivered_in_gemini_web_request_input() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = started["thread"]["id"]
        .as_str()
        .context("thread id")?
        .to_string();

    send(&mut app, &thread, "initial turn").await?;

    let body = "Foreign sender: {\"actorId\":\"sender-session\"}\nQuick coordination check.";
    let _ = rpc(
        &mut app,
        "thread/inject_items",
        json!({
            "threadId": thread,
            "items": [{
                "type": "agent_message",
                "author": "/root/worker",
                "recipient": "/root",
                "content": [{"type": "input_text", "text": body}],
            }],
        }),
    )
    .await?;

    send(&mut app, &thread, "follow-up turn").await?;

    let req = captured(home)?;
    let input = req["input"].as_array().context("request input array")?;
    let agent_msg = input
        .iter()
        .find(|item| item["type"] == "agent_message")
        .context("expected agent_message in Gemini Web request input")?;
    assert_eq!(agent_msg["author"], "/root/worker");
    assert_eq!(agent_msg["recipient"], "/root");
    assert_eq!(agent_msg["content"][0]["type"], "input_text");
    assert_eq!(agent_msg["content"][0]["text"], body);
    Ok(())
}

#[tokio::test]
async fn devbox_disconnect_preserves_midturn_notices_for_next_exchange() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    std::fs::write(home.join("mode"), "72")?;
    std::fs::write(home.join("exit-during-tool"), "")?;
    let mut app = launch(home).await?;
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": home,
            "modelProvider": "gemini-web",
        }),
    )
    .await?;
    let thread = started["thread"]["id"]
        .as_str()
        .context("thread id")?
        .to_string();
    let _turn = rpc(
        &mut app,
        "turn/start",
        json!({
            "threadId": thread,
            "input": [{"type": "text", "text": "worker exits mid-tool"}],
        }),
    )
    .await?;
    let _ = notification(&mut app, "item/reasoning/summaryTextDelta").await?;
    let ticket = ticket(&captured(home)?)?;

    let mut running = Box::pin(
        Call::Exec {
            request: fresh_request(),
            input: r#"const result = await tools.exec_command({
            cmd: "until test -f release; do sleep 0.02; done; echo finished",
            timeout_ms: 15000
        })
        text(result.output)"#
                .into(),
        }
        .invoke(ticket),
    );
    tokio::select! {
        result = &mut running => anyhow::bail!("command did not block: {result:?}"),
        started = timeout(LIMIT, async {
            while notification(&mut app, "item/started").await?["item"]["type"] != "commandExecution" {}
            Ok::<_, anyhow::Error>(())
        }) => started??,
    }
    timeout(LIMIT, async {
        while !home.join("worker-exited").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;

    // Inject a mid-turn agent_message while suspended, then disconnect the
    // Devbox caller so responder.respond() hits BrokenPipe.
    let body = "Mid-turn mail during Devbox disconnect.";
    let _ = rpc(
        &mut app,
        "thread/inject_items",
        json!({
            "threadId": thread,
            "items": [{
                "type": "agent_message",
                "author": "/root/worker",
                "recipient": "/root",
                "content": [{"type": "input_text", "text": body}],
            }],
        }),
    )
    .await?;
    drop(running);
    std::fs::write(home.join("release"), "")?;

    let completed = notification(&mut app, "turn/completed").await?;
    assert_eq!(completed["turn"]["status"], "completed", "{completed}");

    // Start a fresh turn; the stashed mid-turn notice must be carried forward
    // even though sampled_through already advanced when turn 1 completed.
    std::fs::remove_file(home.join("exit-during-tool"))?;
    send(&mut app, &thread, "follow-up after disconnect").await?;

    let req = captured(home)?;
    let input = req["input"].as_array().context("request input array")?;
    let agent_msg = input
        .iter()
        .find(|item| item["type"] == "agent_message")
        .context("expected stashed agent_message in follow-up Gemini Web request")?;
    assert_eq!(agent_msg["author"], "/root/worker");
    assert_eq!(agent_msg["recipient"], "/root");
    assert_eq!(agent_msg["content"][0]["type"], "input_text");
    assert_eq!(agent_msg["content"][0]["text"], body);
    Ok(())
}

#[tokio::test]
async fn gemini_web_first_request_guidance_snapshot() -> Result<()> {
    const MACOS_SHELL_HINT: &str =
        "- On macOS, set `shell` to `bash` unless the task requires another shell.";
    let home = TempDir::new()?;
    let home = home.path();
    let project = TempDir::new()?;
    let cwd = project.path();
    let helpers = TempDir::new()?;
    for name in ["mfinspect", "mcat", "msymbol", "mrun", "mchanges"] {
        let path = helpers.path().join(name);
        #[cfg(unix)]
        codex_utils_cargo_bin::write_executable(&path, "")?;
        #[cfg(not(unix))]
        std::fs::write(&path, "")?;
    }
    let helper_path = helpers.path().display().to_string();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "approval_policy = \"never\"\n[shell_environment_policy.set]\nPATH = {helper_path:?}\n"
        ),
    )?;
    std::fs::write(home.join("mode"), "72")?;

    let mut app = launch_as(home, "mekugi").await?;
    let mut env = serde_json::to_value(app.auto_env_params()?)?;
    env["cwd"] = json!(cwd);
    let started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": cwd,
            "environments": [env],
            "modelProvider": "gemini-web",
            "model": "72",
            "config": {"gemini_web": {"workspace_context": true}}
        }),
    )
    .await?;
    let thread = started["thread"]["id"].as_str().unwrap();

    send(&mut app, thread, "Inspect the available tools.").await?;
    let req1 = captured(home)?;
    let input1 = req1["input"].as_array().context("request input array")?;
    let first_msg = input1[0]["content"][0]["text"]
        .as_str()
        .context("first guidance message text")?;
    let second_msg = input1[1]["content"][0]["text"]
        .as_str()
        .context("follow-up actions message text")?;
    assert!(
        first_msg.contains("### Session shell helpers"),
        "missing shell helpers in first Gemini Web request: {first_msg}"
    );
    assert!(
        second_msg.contains("<follow_up_actions>"),
        "expected follow_up_actions immediately after first-request guidance: {second_msg}"
    );
    assert_eq!(
        first_msg.lines().any(|line| line == MACOS_SHELL_HINT),
        cfg!(target_os = "macos")
    );
    let normalized_first = first_msg
        .lines()
        .filter(|line| *line != MACOS_SHELL_HINT)
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    let devbox_specs = codex_app_server::devbox_tool_specs();
    let snapshot = format!(
        "# first_request_guidance\n{normalized_first}\n\n# follow_up_actions\n{second_msg}\n\n# devbox_tool_specs\n{}",
        serde_json::to_string_pretty(&devbox_specs)?
    );
    insta::assert_snapshot!("gemini_web_first_request_guidance", snapshot);

    // Follow-up turn must not repeat the first-request guidance once cursor is set.
    send(&mut app, thread, "Second turn.").await?;
    let req2 = captured(home)?;
    let input2_str = req2["input"].to_string();
    assert!(
        !input2_str.contains("# Mekugi Devbox"),
        "follow-up turn should not repeat first-request guidance: {input2_str}"
    );
    assert!(input2_str.contains("Second turn."));
    Ok(())
}

#[tokio::test]
async fn gemini_web_chat_mode_and_reasoning_effort() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();
    let cwd = home.join("work");
    std::fs::create_dir_all(&cwd)?;
    std::fs::write(home.join("mode"), "72")?;
    let mut app = launch(home).await?;

    // Picker model/list (no threadId) exposes Low/Medium/High thinking levels.
    let picker = rpc(
        &mut app,
        "model/list",
        json!({"modelProvider":"gemini-web"}),
    )
    .await?;
    let picker_efforts: Vec<&str> = picker["data"][0]["supportedReasoningEfforts"]
        .as_array()
        .context("picker supportedReasoningEfforts")?
        .iter()
        .filter_map(|row| row["reasoningEffort"].as_str())
        .collect();
    assert_eq!(picker_efforts, vec!["low", "medium", "high"]);
    assert_eq!(picker["data"][0]["defaultReasoningEffort"], "low");

    let mut env = serde_json::to_value(app.auto_env_params()?)?;
    env["cwd"] = json!(cwd);

    // Work mode (default) hides reasoning efforts and sends mode="work", effort=null.
    let work_started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": cwd,
            "environments": [env.clone()],
            "modelProvider": "gemini-web",
            "model": "72",
            "config": {"gemini_web": {"workspace_context": false}}
        }),
    )
    .await?;
    let work_thread = work_started["thread"]["id"].as_str().unwrap().to_string();
    let work_catalog = rpc(&mut app, "model/list", json!({"threadId": work_thread})).await?;
    assert_eq!(
        work_catalog["data"][0]["supportedReasoningEfforts"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    send(&mut app, &work_thread, "work turn").await?;
    let work_req = captured(home)?;
    assert_eq!(work_req["mode"], "work");
    assert!(work_req["effort"].is_null(), "{work_req}");

    // Chat mode exposes reasoning efforts, sends mode="chat" + effort, and persists on resume.
    let chat_started = rpc(
        &mut app,
        "thread/start",
        json!({
            "cwd": cwd,
            "environments": [env],
            "modelProvider": "gemini-web",
            "model": "72",
            "config": {
                "gemini_web": {"workspace_context": false, "mode": "chat"},
                "model_reasoning_effort": "high"
            }
        }),
    )
    .await?;
    let chat_thread = chat_started["thread"]["id"].as_str().unwrap().to_string();
    let chat_catalog = rpc(&mut app, "model/list", json!({"threadId": chat_thread})).await?;
    let chat_efforts: Vec<&str> = chat_catalog["data"][0]["supportedReasoningEfforts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["reasoningEffort"].as_str())
        .collect();
    assert_eq!(chat_efforts, vec!["low", "medium", "high"]);
    send(&mut app, &chat_thread, "chat high turn").await?;
    let chat_req = captured(home)?;
    assert_eq!(chat_req["mode"], "chat");
    assert_eq!(chat_req["effort"], "high");

    // Cold resume preserves chat mode and effort.
    drop(app);
    let mut app = launch(home).await?;
    let resumed = rpc(&mut app, "thread/resume", json!({"threadId": chat_thread})).await?;
    assert_eq!(resumed["reasoningEffort"], "high");
    send(&mut app, &chat_thread, "chat resumed turn").await?;
    let resumed_req = captured(home)?;
    assert_eq!(resumed_req["mode"], "chat");
    assert_eq!(resumed_req["effort"], "high");
    Ok(())
}
