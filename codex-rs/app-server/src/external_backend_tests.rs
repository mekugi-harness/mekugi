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
        print(json.dumps({{"event":"session/bound","threadId":tid,"turnId":turn_id,"continuationToken":"next-cursor","remoteSessionId":cid,"remoteResponseId":"r_1","remoteChoiceId":"rc_1","accountId":"acct-1"}}), flush=True)
        print(json.dumps({{"event":"item/delta","threadId":tid,"turnId":turn_id,"itemId":"msg-1","kind":"agentMessage","delta":"hello"}}), flush=True)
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
        continuation_token: None,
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

    let (tx, mut rx) = mpsc::channel(16);
    let first_preload = RolloverPreloadPayload {
        instructions: Some("first turn standing instructions".to_string()),
        sources: Vec::new(),
        previous_preload_source: None,
    };
    let first_attachments = vec![ExternalTurnAttachment {
        name: "shot.png".to_string(),
        mime_type: "image/png".to_string(),
        data_base64: "iVBORw0KGgo=".to_string(),
    }];
    let mut first = manager.admit_turn(thread_id, "turn-1".into())?;
    assert!(manager.admit_turn(thread_id, "collision".into()).is_err());
    let other = manager.admit_turn(ThreadId::new(), "parallel".into())?;
    let final_event = manager
        .run_turn(
            db.as_ref(),
            &mut first,
            "hi".to_string(),
            tmp.path().display().to_string(),
            Some("gemini-2.5-pro".to_string()),
            first_attachments,
            Some(first_preload.clone()),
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

    // Follow-up turn in the bound session must NOT duplicate first-turn preload.
    let (tx2, _rx2) = mpsc::channel(16);
    drop(other);
    drop(first);
    let mut second = manager.admit_turn(thread_id, "turn-2".into())?;
    let second_event = manager
        .run_turn(
            db.as_ref(),
            &mut second,
            "follow up".to_string(),
            tmp.path().display().to_string(),
            Some("gemini-2.5-pro".to_string()),
            Vec::new(),
            Some(first_preload),
            tx2,
        )
        .await?;
    assert!(matches!(
        second_event,
        ExternalRunnerEvent::TurnCompleted { .. }
    ));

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
    let log_lines: Vec<serde_json::Value> = log_contents
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid runner request json"))
        .collect();
    let turn1 = log_lines
        .iter()
        .find(|v| v.get("turnId").and_then(|t| t.as_str()) == Some("turn-1"))
        .expect("turn-1 logged");
    assert_eq!(
        turn1
            .pointer("/preload/instructions")
            .and_then(|v| v.as_str()),
        Some("first turn standing instructions")
    );
    assert_eq!(
        turn1
            .pointer("/attachments/0/name")
            .and_then(|v| v.as_str()),
        Some("shot.png")
    );
    let turn2 = log_lines
        .iter()
        .find(|v| v.get("turnId").and_then(|t| t.as_str()) == Some("turn-2"))
        .expect("turn-2 logged");
    assert!(turn2.get("preload").is_none());
    assert_eq!(turn2["continuationToken"], "next-cursor");
    assert_eq!(after_reset.continuation_token, None);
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

#[tokio::test]
async fn first_turn_standing_instructions_and_skill_catalog_render() -> anyhow::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path().join("home");
    let codex_home = home.join(".codex");
    let cwd = tmp.path().join("repo");
    std::fs::create_dir_all(home.join(".agents/memories"))?;
    std::fs::create_dir_all(&codex_home)?;
    std::fs::create_dir_all(&cwd)?;

    std::fs::write(home.join(".agents/memories/CORE.md"), "core memory rules")?;
    std::fs::write(
        home.join(".agents/memories/INDEX.md"),
        "memory index entries",
    )?;
    std::fs::write(codex_home.join("AGENTS.md"), "global agent rules")?;
    std::fs::write(cwd.join("AGENTS.md"), "repo agent rules")?;

    let standing = crate::external_backend_lifecycle::collect_standing_instructions(
        Some(&home),
        &codex_home,
        &cwd,
    )
    .await
    .expect("standing instructions collected");
    assert!(standing.contains("core memory rules"));
    assert!(standing.contains("memory index entries"));
    assert!(standing.contains("global agent rules"));
    assert!(standing.contains("repo agent rules"));
    // Deduplicates ~/.codex/AGENTS.md when codex_home == home/.codex.
    assert_eq!(standing.matches("global agent rules").count(), 1);

    let enabled_path = tmp.path().join("skills/alpha/SKILL.md");
    let disabled_path = tmp.path().join("skills/beta/SKILL.md");
    let skills = vec![
        codex_skills::SkillMetadata {
            name: "alpha".to_string(),
            description: "Alpha long description".to_string(),
            short_description: Some("Alpha short".to_string()),
            interface: None,
            dependencies: None,
            policy: None,
            path_to_skills_md: enabled_path.abs().into(),
            scope: codex_protocol::protocol::SkillScope::User,
            plugin_id: None,
            remote_plugin_id: None,
        },
        codex_skills::SkillMetadata {
            name: "beta".to_string(),
            description: "Beta disabled".to_string(),
            short_description: None,
            interface: None,
            dependencies: None,
            policy: None,
            path_to_skills_md: disabled_path.abs().into(),
            scope: codex_protocol::protocol::SkillScope::User,
            plugin_id: None,
            remote_plugin_id: None,
        },
    ];
    let mut disabled = std::collections::HashSet::new();
    disabled.insert(disabled_path.abs().into());
    let catalog =
        crate::external_backend_lifecycle::render_skill_catalog_section(&skills, &disabled)
            .expect("catalog rendered");
    assert!(catalog.contains("## Skills"));
    assert!(catalog.contains("- alpha: Alpha short"));
    assert!(!catalog.contains("beta"));
    Ok(())
}

#[tokio::test]
async fn prepare_external_turn_input_handles_skills_mentions_and_media() -> anyhow::Result<()> {
    let tmp = TempDir::new()?;
    let cwd = tmp.path();

    let skill_dir = cwd.join("skills/demo");
    std::fs::create_dir_all(&skill_dir)?;
    let skill_md = skill_dir.join("SKILL.md");
    std::fs::write(&skill_md, "# Demo Skill\nFollow demo steps.")?;

    let text_file = cwd.join("notes.txt");
    std::fs::write(&text_file, "hello from mentioned file")?;

    let local_img = cwd.join("diagram.png");
    std::fs::write(&local_img, [0x89u8, 0x50, 0x4E, 0x47])?;

    let mentioned_pdf = cwd.join("spec.pdf");
    std::fs::write(&mentioned_pdf, b"%PDF-1.4")?;

    let inputs = vec![
        codex_app_server_protocol::UserInput::Text {
            text: "Please review $demo and @notes.txt".to_string(),
            text_elements: Vec::new(),
        },
        codex_app_server_protocol::UserInput::Skill {
            name: "demo".to_string(),
            path: skill_md.clone(),
        },
        codex_app_server_protocol::UserInput::Mention {
            name: "notes.txt".to_string(),
            path: "notes.txt".to_string(),
        },
        codex_app_server_protocol::UserInput::Mention {
            name: "spec.pdf".to_string(),
            path: "spec.pdf".to_string(),
        },
        codex_app_server_protocol::UserInput::LocalImage {
            path: local_img.clone(),
            detail: None,
        },
        codex_app_server_protocol::UserInput::Image {
            image: codex_app_server_protocol::ImageReference::Inline {
                url: "data:image/jpeg;base64,/9j/4AAQ".into(),
            },
            detail: None,
        },
    ];

    let prepared =
        crate::external_backend_lifecycle::prepare_external_turn_input(&inputs, cwd).await;
    // Runner prompt includes attached SKILL.md and mentioned text file.
    assert!(prepared.prompt_for_runner.contains("<skill>"));
    assert!(prepared.prompt_for_runner.contains("<name>demo</name>"));
    assert!(prepared.prompt_for_runner.contains("Follow demo steps."));
    assert!(prepared.prompt_for_runner.contains("<file path="));
    assert!(
        prepared
            .prompt_for_runner
            .contains("hello from mentioned file")
    );
    // Binary/media items are forwarded as ExternalTurnAttachment entries.
    assert_eq!(prepared.attachments.len(), 3);
    assert!(
        prepared
            .attachments
            .iter()
            .any(|a| a.name == "spec.pdf" && a.mime_type == "application/pdf")
    );
    assert!(
        prepared
            .attachments
            .iter()
            .any(|a| a.name == "diagram.png" && a.mime_type == "image/png")
    );
    assert!(
        prepared
            .attachments
            .iter()
            .any(|a| a.mime_type == "image/jpeg" && a.data_base64 == "/9j/4AAQ")
    );
    Ok(())
}
