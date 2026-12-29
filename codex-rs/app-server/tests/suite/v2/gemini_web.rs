use anyhow::Result;
use app_test_support::TestAppServer;
use codex_app_server_protocol::JSONRPCMessage;
use codex_code_mode::receipt_delivery::TurnReceipt;
use codex_code_mode::receipts::ReceiptRecorder;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::time::Duration;
use tempfile::TempDir;
use tokio::time::timeout;

#[tokio::test]
async fn gemini_web_replays_live_items_after_restart() -> Result<()> {
    let home = TempDir::new()?;
    let runner = home.path().join("runner.py");
    std::fs::write(
        &runner,
        r#"import json, os, socket, sys, uuid
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] != "turn/start":
        continue
    def emit(event, **data):
        print(json.dumps(dict(event=event, threadId=req["threadId"], turnId=req["turnId"], **data)), flush=True)
    emit("item/delta", kind="reasoning", delta="Looking ")
    emit("item/delta", kind="reasoning", delta="for definitions")
    ticket = uuid.UUID(json.loads(req["prompt"].split("// @exec: ")[-1])["receipt"])
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(os.path.join(os.environ["XDG_STATE_HOME"], "mekugi", ticket.hex + ".sock"))
        s.sendall(os.environ["TEST_RECEIPT"].encode())
        s.shutdown(socket.SHUT_WR)
        assert s.recv(1) == b"\x01"
    emit("item/delta", kind="agentMessage", delta="Found it")
    emit("turn/completed", id=req["id"], stopReason="end_turn")
"#,
    )?;
    let recorder = ReceiptRecorder::new();
    recorder.record_run("cat README.md".into(), None, Some(0), Some("foo"));
    recorder.record_run("rg needle src/".into(), None, Some(1), None);
    recorder.record_file_change("demo".into(), None, Some("new"), None);
    let receipt = serde_json::to_string(&TurnReceipt {
        started_at_ms: 100,
        completed_at_ms: 110,
        items: recorder.build_turn_items(home.path(), None),
    })?;
    let launch = || {
        TestAppServer::builder()
            .with_codex_home(home.path())
            .with_env_overrides(&[
                ("XDG_STATE_HOME", home.path().to_str()),
                (
                    "MEKUGI_GEMINI_RUNNER_CMD",
                    Some(&format!("python3 {}", runner.display())),
                ),
                ("TEST_RECEIPT", Some(&receipt)),
            ])
            .build_initialized()
    };
    let mut server = launch().await?;
    let start = server
        .send_request(
            "thread/start",
            Some(json!({
                "modelProvider": "gemini-web", "cwd": home.path(),
            })),
        )
        .await?;
    let started: Value = server.read_response(start).await?;
    let id = &started["thread"]["id"];
    server
        .send_request(
            "turn/start",
            Some(json!({
                "threadId": id, "input": [{"type":"text", "text":"look up needle"}],
            })),
        )
        .await?;

    let mut live = Vec::new();
    let mut reasoning = String::new();
    timeout(Duration::from_secs(20), async {
        loop {
            match server.read_next_message().await? {
                JSONRPCMessage::Notification(n) => {
                    let params = n.params.unwrap_or_default();
                    match n.method.as_str() {
                        "item/reasoning/summaryTextDelta" => {
                            assert_eq!(params["summaryIndex"], 0);
                            reasoning.push_str(params["delta"].as_str().unwrap());
                        }
                        "item/completed" => live.push(params["item"].clone()),
                        "turn/completed" => {
                            assert_eq!(params["turn"]["status"], "completed", "{params}");
                            break;
                        }
                        _ => {}
                    }
                }
                JSONRPCMessage::Error(e) => anyhow::bail!("{e:?}"),
                _ => {}
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert_eq!(reasoning, "Looking for definitions");
    assert_eq!(live.len(), 6, "{live:?}");
    assert_eq!(live[0]["type"], "userMessage");
    assert_eq!(live[1]["summary"], json!([reasoning]));
    assert_eq!(live[1]["content"], json!([]));
    assert_eq!(live[2]["commandActions"][0]["type"], "read");
    assert_eq!(live[3]["commandActions"][0]["type"], "search");
    assert_eq!(live[4]["type"], "fileChange");
    assert_eq!(live[5]["text"], "Found it");
    drop(server);

    let mut server = launch().await?;
    let resume = server
        .send_request("thread/resume", Some(json!({"threadId":id})))
        .await?;
    let resumed: Value = server.read_response(resume).await?;
    assert_eq!(resumed["thread"]["turns"][0]["items"], json!(live));
    let list = server
        .send_request(
            "thread/turns/list",
            Some(json!({
                "threadId": id, "itemsView":"full",
            })),
        )
        .await?;
    let page: Value = server.read_response(list).await?;
    assert_eq!(page["data"][0]["items"], json!(live));
    Ok(())
}
