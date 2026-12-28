use super::*;
use codex_state::SqliteConfig;
use codex_state::ThreadExternalBackend;
use codex_state::ThreadMetadataBuilder;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

#[test]
fn gemini_web_capabilities_reject_rollback_fork_and_side_threads() {
    let caps = capabilities_for_provider(GEMINI_WEB_PROVIDER_ID).expect("gemini-web caps");
    assert_eq!(
        caps,
        ThreadCapabilities {
            rollback: false,
            fork: false,
            side_threads: false,
            context_reset: true,
        }
    );
    assert!(
        check_provider_supports_operation(
            GEMINI_WEB_PROVIDER_ID,
            ExternalBackendOperation::Rollback
        )
        .is_err()
    );
    assert!(
        check_provider_supports_operation(GEMINI_WEB_PROVIDER_ID, ExternalBackendOperation::Fork)
            .is_err()
    );
    assert!(
        check_provider_supports_operation(
            GEMINI_WEB_PROVIDER_ID,
            ExternalBackendOperation::SideThread
        )
        .is_err()
    );
    assert!(
        check_provider_supports_operation("openai", ExternalBackendOperation::Rollback).is_ok()
    );
    assert!(check_provider_supports_operation("openai", ExternalBackendOperation::Fork).is_ok());
    assert!(
        check_provider_supports_operation("openai", ExternalBackendOperation::SideThread).is_ok()
    );
}

#[tokio::test]
async fn external_backend_manager_runs_turn_and_context_reset_rollover() -> anyhow::Result<()> {
    let tmp = TempDir::new()?;
    let log_path = tmp.path().join("runner.log");
    let script_path = tmp.path().join("mock_runner.py");
    std::fs::write(
        &script_path,
        format!(
            r#"import json, sys
log_path = {log_path:?}
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    with open(log_path, "a") as f:
        f.write(line + "\n")
    m = req["method"]
    if m == "turn/start":
        tid = req["threadId"]
        turn_id = req["turnId"]
        cid = req.get("remoteSessionId") or "c_new_1"
        print(json.dumps({{"event":"session/bound","threadId":tid,"remoteSessionId":cid,"remoteResponseId":"r_1","remoteChoiceId":"rc_1","accountId":"acct-1"}}), flush=True)
        print(json.dumps({{"event":"item/delta","threadId":tid,"turnId":turn_id,"itemId":"msg-1","kind":"agentMessage","delta":"hello"}}), flush=True)
        print(json.dumps({{"event":"item/completed","threadId":tid,"turnId":turn_id,"item":{{"type":"agentMessage","id":"msg-1","text":"hello"}}}}), flush=True)
        print(json.dumps({{"event":"turn/completed","id":req["id"],"threadId":tid,"turnId":turn_id,"stopReason":"end_turn"}}), flush=True)
    elif m in ("session/delete", "turn/interrupt", "shutdown"):
        print(json.dumps({{"event":"rpc/ok","id":req["id"]}}), flush=True)
"#,
            log_path = log_path.display().to_string()
        ),
    )?;

    let db = StateRuntime::init(
        SqliteConfig::new_for_testing(tmp.path().abs()),
        "test".into(),
    )
    .await?;
    let thread_id = ThreadId::new();
    let mut meta = ThreadMetadataBuilder::new(
        thread_id,
        tmp.path().join("rollout.jsonl"),
        chrono::Utc::now(),
        codex_protocol::protocol::SessionSource::Mcp,
    )
    .with_model_provider(Some(GEMINI_WEB_PROVIDER_ID.to_string()))
    .build(GEMINI_WEB_PROVIDER_ID);
    meta.cwd = tmp.path().to_path_buf();
    db.upsert_thread(&meta).await?;
    db.upsert_thread_external_backend(&ThreadExternalBackend {
        thread_id,
        backend_kind: GEMINI_WEB_PROVIDER_ID.to_string(),
        remote_session_id: None,
        remote_response_id: None,
        remote_choice_id: None,
        account_id: Some("acct-1".to_string()),
        pending_preload_json: None,
        backend_metadata_json: None,
        updated_at: 1,
    })
    .await?;

    let manager = ExternalBackendManager::with_command(ExternalRunnerCommand {
        program: "python3".to_string(),
        args: vec![script_path.display().to_string()],
    });

    let (tx, mut rx) = mpsc::unbounded_channel();
    let final_event = manager
        .run_turn(
            Some(db.as_ref()),
            thread_id,
            "turn-1".to_string(),
            "hi".to_string(),
            tmp.path().display().to_string(),
            Some("gemini-2.5-pro".to_string()),
            tx,
        )
        .await?;
    assert!(matches!(
        final_event,
        ExternalRunnerEvent::TurnCompleted { .. }
    ));

    let mut received = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        received.push(ev);
    }
    assert!(received.iter().any(|ev| matches!(ev, ExternalRunnerEvent::SessionBound { remote_session_id, .. } if remote_session_id == "c_new_1")));
    assert!(
        received.iter().any(
            |ev| matches!(ev, ExternalRunnerEvent::ItemDelta { delta, .. } if delta == "hello")
        )
    );

    // Cursor was persisted in SQLite.
    let bound = db.get_thread_external_backend(thread_id).await?.unwrap();
    assert_eq!(bound.remote_session_id.as_deref(), Some("c_new_1"));

    // Context reset deletes old remote session and stages rollover preload.
    let preload = RolloverPreloadPayload {
        instructions: Some("standing instructions".to_string()),
        sources: vec!["prev-agent-preload".to_string()],
        previous_preload_source: Some("prev-agent-preload".to_string()),
    };
    let old_cid = manager
        .reset_thread_session(db.as_ref(), thread_id, preload.clone())
        .await?;
    assert_eq!(old_cid.as_deref(), Some("c_new_1"));

    let after_reset = db.get_thread_external_backend(thread_id).await?.unwrap();
    assert_eq!(after_reset.remote_session_id, None);
    let stored_preload: RolloverPreloadPayload =
        serde_json::from_str(after_reset.pending_preload_json.as_deref().unwrap())?;
    assert_eq!(stored_preload, preload);

    manager
        .interrupt_turn(thread_id, "turn-1".to_string())
        .await?;
    let log_contents = std::fs::read_to_string(&log_path)?;
    assert!(log_contents.contains(r#""method":"session/delete""#));
    assert!(log_contents.contains(r#""remoteSessionId":"c_new_1""#));
    assert!(log_contents.contains(r#""method":"turn/interrupt""#));

    db.close().await;
    Ok(())
}

#[tokio::test]
async fn external_rollout_init_and_append_round_trip() -> anyhow::Result<()> {
    let codex_home = tempfile::tempdir()?;
    let thread_id = ThreadId::new();
    let cwd = codex_home.path().join("workspace");
    std::fs::create_dir_all(&cwd)?;
    let now = chrono::Utc::now();

    let rollout_path = crate::external_backend_lifecycle::init_external_rollout(
        codex_home.path(),
        thread_id,
        &cwd,
        now,
    )
    .await?;
    assert!(rollout_path.exists());

    let turn_id = "turn-e2e-1".to_string();
    let items = vec![
        codex_rollout::RolloutItem::EventMsg(codex_protocol::protocol::EventMsg::TurnStarted(
            codex_protocol::protocol::TurnStartedEvent {
                turn_attribution: None,
                turn_id: turn_id.clone(),
                root_turn_id: Some(turn_id.clone()),
                trace_id: None,
                started_at: Some(now.timestamp()),
                model_context_window: None,
            },
        )),
        codex_rollout::RolloutItem::EventMsg(codex_protocol::protocol::EventMsg::UserMessage(
            codex_protocol::protocol::UserMessageEvent {
                message: "hello native gemini".to_string(),
                ..Default::default()
            },
        )),
        codex_rollout::RolloutItem::EventMsg(codex_protocol::protocol::EventMsg::AgentReasoning(
            codex_protocol::protocol::AgentReasoningEvent {
                text: "thinking".to_string(),
            },
        )),
        codex_rollout::RolloutItem::EventMsg(codex_protocol::protocol::EventMsg::AgentMessage(
            codex_protocol::protocol::AgentMessageEvent {
                moderation: None,
                message: "hi from native gemini".to_string(),
                phase: None,
                memory_citation: None,
                delivery: None,
                questions: None,
            },
        )),
        codex_rollout::RolloutItem::EventMsg(codex_protocol::protocol::EventMsg::TurnComplete(
            codex_protocol::protocol::TurnCompleteEvent {
                root_turn_id: Some(turn_id.clone()),
                turn_id,
                last_agent_message: Some("hi from native gemini".to_string()),
                error: None,
                started_at: Some(now.timestamp()),
                completed_at: Some(now.timestamp()),
                duration_ms: Some(12),
                time_to_first_token_ms: None,
            },
        )),
    ];
    for item in &items {
        codex_rollout::append_rollout_item_to_path(&rollout_path, item).await?;
    }

    let raw = std::fs::read_to_string(&rollout_path)?;
    assert!(raw.contains(GEMINI_WEB_PROVIDER_ID));
    assert!(raw.contains("hello native gemini"));
    assert!(raw.contains("hi from native gemini"));
    assert!(raw.lines().count() >= 6);
    Ok(())
}
