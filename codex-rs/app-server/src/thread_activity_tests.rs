use super::*;
use codex_app_server_protocol::CollabAgentTool;
use codex_app_server_protocol::command_display;
use pretty_assertions::assert_eq;

#[test]
fn command_waits_name_the_blocking_command() {
    let label = |commands: &[&str]| {
        let commands: Vec<String> = commands.iter().map(|c| (*c).to_owned()).collect();
        command_wait_label(&commands)
    };
    for (commands, expected) in [
        (&["cargo test"][..], "Waiting for cargo test"),
        (
            &["cd app && cargo build && cargo test | tail -5"],
            "Waiting for cargo build && cargo test | tail -5",
        ),
        (&["set -e\n# check\njust test"], "Waiting for just test"),
        (&["cargo fmt\ncargo test"], "Waiting for cargo fmt …"),
        (&["sleep 60", "b", "c"], "Waiting for sleep 60 and 2 more"),
        (
            &["API_KEY=abcdefghijklmnop deploy"],
            "Waiting for API_KEY=[REDACTED_SECRET] deploy",
        ),
    ] {
        assert_eq!(label(commands).as_deref(), Some(expected));
    }
    assert_eq!(label(&[]), None);
    assert_eq!(label(&[" "]), None);
    let long = label(&[&"é".repeat(200), "b"]).expect("label");
    assert!(long.len() <= MAX_LABEL_BYTES && long.ends_with("… and 1 more"));
}

#[test]
fn command_labels_keep_classification_and_read_count_only() {
    for (script, label) in [
        ("cat private.txt", "Reading 1 file"),
        ("cat first.txt second.txt", "Reading 2 files"),
        ("cat *.txt", "Reading files"),
        ("rg private-pattern first.txt", "Searching patterns"),
        ("make private-target", "Running a command"),
    ] {
        let argv = ["bash", "-lc", script].map(str::to_owned);
        let display = command_display(&argv, None, None, "").expect("command display");
        assert_eq!(command_action(Some(&display)), label);
    }
}

#[test]
fn recipient_labels_keep_leaf_names_but_not_thread_ids() {
    let names = [
        "/root/reviewer/parser",
        "/root/tests",
        "01a236f0-0000-7000-8000-000000000000",
    ];
    assert_eq!(
        with_recipients(
            "Waiting for",
            "Waiting for agents",
            names.into_iter().filter_map(recipient_name)
        ),
        "Waiting for parser, tests",
    );
}

#[tokio::test]
async fn family_activity_follows_open_items_live_operations_and_streamed_calls()
-> anyhow::Result<()> {
    use crate::outgoing_message::ConnectionId;
    use crate::outgoing_message::OutgoingEnvelope;
    use crate::outgoing_message::OutgoingMessage;
    use crate::outgoing_message::ThreadScopedOutgoingMessageSender;
    use crate::thread_state::ThreadStateManager;
    use codex_app_server_protocol::CollabAgentToolCallStatus::*;
    use codex_app_server_protocol::ItemCompletedNotification;
    use codex_app_server_protocol::ItemStartedNotification;

    use codex_app_server_protocol::CodeModeInputDeltaNotification;
    use codex_app_server_protocol::CommandExecutionStatus;
    use codex_app_server_protocol::FileChangePatchUpdatedNotification;
    use codex_app_server_protocol::FileUpdateChange;
    use codex_app_server_protocol::PatchChangeKind;

    let home = tempfile::TempDir::new()?;
    let config = core_test_support::load_default_config_for_test(&home).await;
    let manager = Arc::new(
        codex_core::test_support::thread_manager_with_models_provider_and_home(
            codex_login::CodexAuth::create_dummy_chatgpt_auth_for_testing(),
            config.model_provider.clone(),
            config.codex_home.to_path_buf(),
            Arc::new(codex_exec_server::EnvironmentManager::default_for_tests()),
        ),
    );
    let codex_core::NewThread {
        thread_id, thread, ..
    } = manager
        .start_thread(codex_core::StartThreadOptions::new(config))
        .await?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let outgoing = Arc::new(OutgoingMessageSender::new(tx));
    let subscriptions = ThreadStateManager::new();
    outgoing.bind_families(Arc::downgrade(&manager), subscriptions.clone());
    let observer = ConnectionId(1);
    subscriptions
        .connection_initialized(observer, Default::default())
        .await;
    assert!(
        subscriptions
            .try_add_connection_to_thread(thread_id, observer)
            .await
    );
    let mut sender = ThreadScopedOutgoingMessageSender::new(outgoing, vec![], thread_id);
    sender.live_items = Some(LiveItems::new("turn"));
    let watch = ThreadWatchManager::new();
    let id = thread_id.to_string();
    watch.note_turn_started(&id).await;
    sender.family_activity = Some(FamilyActivity::new(
        Arc::downgrade(&thread),
        thread_id,
        watch.clone(),
    ));

    let worker = ThreadId::new().to_string();
    let start = |payload| {
        ServerNotification::ItemStarted(ItemStartedNotification::new(
            thread_id.to_string(),
            "turn".into(),
            payload,
            1,
        ))
    };
    let wait = |id: &str, status: codex_app_server_protocol::CollabAgentToolCallStatus| {
        let named = id.starts_with("named");
        let payload = ThreadItemPayload::CollabAgentToolCall {
            id: id.to_owned(),
            tool: CollabAgentTool::Wait,
            status: status.clone(),
            sender_thread_id: thread_id.to_string(),
            receiver_thread_ids: if named { vec![worker.clone()] } else { vec![] },
            prompt: None,
            model: None,
            reasoning_effort: None,
            agents_states: Default::default(),
            observation: named.then(|| codex_protocol::items::CollabAgentObservation {
                agent_names: vec!["/root/worker".into()],
                wait: None,
            }),
        };
        if status == InProgress {
            start(payload)
        } else {
            ServerNotification::ItemCompleted(ItemCompletedNotification::new(
                thread_id.to_string(),
                "turn".into(),
                payload,
                Some(1),
                2,
            ))
        }
    };
    let thinking = start(ThreadItemPayload::Reasoning {
        id: "reason".into(),
        summary: vec![],
        content: vec![],
    });
    let named = Some("Waiting for worker");
    let generic = Some("Waiting for agents");
    let complete = |payload| {
        ServerNotification::ItemCompleted(ItemCompletedNotification::new(
            thread_id.to_string(),
            "turn".into(),
            payload,
            Some(1),
            2,
        ))
    };
    let command = |id: &str, status: CommandExecutionStatus| ThreadItemPayload::CommandExecution {
        sandbox_type: None,
        model_context: None,
        id: id.to_owned(),
        plugin_id: None,
        script_path: None,
        command: "make build".to_owned(),
        cwd: codex_utils_absolute_path::AbsolutePathBuf::try_from(home.path())
            .expect("temp dir is absolute")
            .into(),
        process_id: None,
        source: Default::default(),
        status,
        command_actions: vec![],
        display: None,
        aggregated_output: None,
        exit_code: None,
        duration_ms: None,
    };
    let reasoning = |id: &str| ThreadItemPayload::Reasoning {
        id: id.to_owned(),
        summary: vec![],
        content: vec![],
    };
    let code_delta = |call_id: &str, offset: u32, delta: &str| {
        ServerNotification::CodeModeInputDelta(CodeModeInputDeltaNotification {
            thread_id: thread_id.to_string(),
            turn_id: "turn".into(),
            call_id: call_id.to_owned(),
            offset,
            delta: delta.to_owned(),
        })
    };
    let live = |id: &str, kind| LiveActivityEvent::Started {
        activity_id: id.into(),
        kind,
        commands: vec![],
        label: None,
    };
    let waiting_on = |id: &str, kind, command: &str| LiveActivityEvent::Started {
        activity_id: id.into(),
        kind,
        commands: vec![command.into()],
        label: None,
    };
    let done = |id: &str| LiveActivityEvent::Completed {
        activity_id: id.into(),
    };
    let finish = |id: &str| LiveActivityEvent::DraftFinished { call_id: id.into() };
    let patch = |id: &str| {
        ServerNotification::FileChangePatchUpdated(FileChangePatchUpdatedNotification {
            thread_id: thread_id.to_string(),
            turn_id: "turn".into(),
            item_id: id.into(),
            changes: vec![FileUpdateChange {
                path: "a.rs".into(),
                kind: PatchChangeKind::Update { move_path: None },
                diff: String::new(),
            }],
            complete: false,
        })
    };
    let mut previous = None;
    let mut check = async |expected: Option<&'static str>| -> anyhow::Result<()> {
        if expected != previous {
            let OutgoingEnvelope::ToConnection {
                connection_id,
                message: OutgoingMessage::AppServerNotification(message),
                ..
            } = rx.try_recv()?
            else {
                panic!("expected family activity")
            };
            assert_eq!(connection_id, observer);
            let ServerNotification::ThreadActivityUpdated(update) = message.notification else {
                panic!("expected a roster update")
            };
            assert_eq!(
                update,
                ThreadActivityUpdatedNotification {
                    root_thread_id: thread_id.to_string(),
                    thread_id: thread_id.to_string(),
                    activity: expected.map(str::to_owned),
                }
            );
            previous = expected;
        }
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        assert_eq!(
            thread
                .observed_thread_extra()
                .await
                .and_then(|extra| extra.activity)
                .as_deref(),
            expected
        );

        Ok(())
    };
    for (event, expected) in [
        (wait("first", InProgress), generic),
        (wait("named", InProgress), named),
        (wait("named", Failed), generic),
        (wait("first", Completed), None),
        (wait("named-2", InProgress), named),
        (wait("named-3", InProgress), named),
        (wait("named-2", Completed), named),
        (wait("named-3", Interrupted), None),
        (wait("last", InProgress), generic),
        (thinking, Some("Thinking")),
        (wait("last", Completed), Some("Thinking")),
        (wait("named", Completed), Some("Thinking")),
        (complete(reasoning("reason")), None),
    ] {
        sender.send_server_notification(event).await;
        check(expected).await?;
    }
    use CommandExecutionStatus::Completed as Exited;
    use CommandExecutionStatus::InProgress as Running;
    use LiveActivityKind::*;

    sender
        .publish_live_activity(&LiveActivityEvent::ResponseWaitStarted)
        .await;
    check(Some("Waiting for model response")).await?;
    sender
        .send_server_notification(start(command("cmd-1", Running)))
        .await;
    check(Some("Running a command")).await?;
    sender
        .send_server_notification(complete(command("cmd-1", Exited)))
        .await;
    check(Some("Waiting for model response")).await?;
    sender
        .publish_live_activity(&LiveActivityEvent::ResponseWaitEnded)
        .await;
    check(None).await?;

    sender
        .send_server_notification(start(reasoning("r-1")))
        .await;
    check(Some("Thinking")).await?;
    sender
        .send_server_notification(start(command("cmd-2", Running)))
        .await;
    check(Some("Running a command")).await?;
    sender
        .publish_live_activity(&live("wait-1", CommandWait))
        .await;
    check(Some("Waiting for a command")).await?;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![ThreadActiveFlag::WaitingOnCommand],
        }
    );
    sender.publish_live_activity(&done("wait-1")).await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![],
        }
    );
    check(Some("Running a command")).await?;
    sender
        .publish_live_activity(&live("reminder-1", ReminderWait))
        .await;
    check(Some("Waiting for a reminder")).await?;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![ThreadActiveFlag::WaitingOnReminder],
        }
    );
    sender.publish_live_activity(&done("reminder-1")).await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![],
        }
    );
    check(Some("Running a command")).await?;
    sender
        .send_server_notification(complete(command("cmd-2", Exited)))
        .await;
    check(Some("Thinking")).await?;
    sender
        .send_server_notification(complete(reasoning("r-1")))
        .await;
    check(None).await?;

    // A background command may finish while another call is still streaming.
    for (event, expected) in [
        (start(command("old", Running)), Some("Running a command")),
        (
            code_delta("cm-1", 0, "await tools."),
            Some("Preparing a tool call"),
        ),
        (
            code_delta("cm-1", 12, "wait_for({"),
            Some("Preparing to wait"),
        ),
        (complete(command("old", Exited)), Some("Preparing to wait")),
        (
            code_delta("cm-1", 22, "}); await utils.replaceFile("),
            Some("Preparing edits"),
        ),
    ] {
        sender.send_server_notification(event).await;
        check(expected).await?;
    }
    for (event, expected) in [
        (finish("cm-1"), None),
        (live("fs-1", FsRead), Some("Reading files")),
        (live("fs-2", FsEdit), Some("Editing files")),
        (done("fs-2"), Some("Reading files")),
        (done("fs-1"), None),
    ] {
        sender.publish_live_activity(&event).await;
        check(expected).await?;
    }
    for (event, expected) in [
        (
            code_delta("cm-2", 0, "tools.mystery(); tools."),
            Some("Preparing a tool call"),
        ),
        (patch("cm-2"), Some("Preparing edits")),
        (
            code_delta("cm-2", 23, "exec_command("),
            Some("Preparing a command"),
        ),
    ] {
        sender.send_server_notification(event).await;
        check(expected).await?;
    }
    sender.publish_live_activity(&finish("cm-2")).await;
    check(None).await?;

    // A reasoning title replaces generic labels and stays between events, but
    // never hides an agent wait, a named command wait or a silent model.
    let summary_delta = |delta: &str| {
        ServerNotification::ReasoningSummaryTextDelta(
            codex_app_server_protocol::ReasoningSummaryTextDeltaNotification {
                thread_id: thread_id.to_string(),
                turn_id: "turn".into(),
                item_id: "r-2".into(),
                delta: delta.to_owned(),
                summary_index: 0,
            },
        )
    };
    let tracing = Some("Tracing the roster");
    for (event, expected) in [
        (start(reasoning("r-2")), Some("Thinking")),
        (summary_delta("**Tracing the"), Some("Thinking")),
        (summary_delta(" roster**"), tracing),
        (summary_delta("\n\nBody text."), tracing),
        (complete(reasoning("r-2")), tracing),
        (start(command("cmd-3", Running)), tracing),
        (wait("named-4", InProgress), named),
        (wait("named-4", Completed), tracing),
        (complete(command("cmd-3", Exited)), tracing),
        (code_delta("cm-3", 0, "tools.exec_command("), tracing),
    ] {
        sender.send_server_notification(event).await;
        check(expected).await?;
    }
    for (event, expected) in [
        (finish("cm-3"), tracing),
        (live("wait-2", CommandWait), tracing),
        (done("wait-2"), tracing),
        (
            waiting_on("wait-3", CommandWait, "cargo test"),
            Some("Waiting for cargo test"),
        ),
        (done("wait-3"), tracing),
        (
            LiveActivityEvent::Started {
                activity_id: "timer".into(),
                kind: ReminderWait,
                commands: vec![],
                label: Some("I'll check\nthe SSD.".into()),
            },
            Some("I'll check the SSD."),
        ),
        (done("timer"), tracing),
        (
            LiveActivityEvent::ResponseWaitStarted,
            Some("Waiting for model response"),
        ),
        (LiveActivityEvent::ResponseWaitEnded, tracing),
        (
            waiting_on("cmd-4", ForegroundCommand, "just build"),
            Some("Waiting for just build"),
        ),
    ] {
        sender.publish_live_activity(&event).await;
        check(expected).await?;
    }
    // A thought after the wait began means the model moved on.
    sender
        .send_server_notification(summary_delta("\n\n**Fixing the build**"))
        .await;
    check(Some("Fixing the build")).await?;
    sender.publish_live_activity(&done("cmd-4")).await;
    check(Some("Fixing the build")).await?;
    sender
        .send_server_notification(complete(ThreadItemPayload::Reasoning {
            id: "r-3".into(),
            summary: vec!["**Checking tests**\n\n<!-- -->".into()],
            content: vec![],
        }))
        .await;
    check(Some("Checking tests")).await?;
    // A steering user message retires the held reasoning title so the next
    // step starts clean instead of replaying the pre-steer thought.
    let user_message = |id: &str| ThreadItemPayload::UserMessage {
        id: id.to_owned(),
        client_id: None,
        content: vec![],
        spilled_path: None,
    };
    for (event, expected) in [
        (start(user_message("steer-1")), None),
        (complete(user_message("steer-1")), None),
        (start(reasoning("r-4")), Some("Thinking")),
        (complete(reasoning("r-4")), None),
        (start(command("cmd-5", Running)), Some("Running a command")),
        (complete(command("cmd-5", Exited)), None),
        (
            complete(ThreadItemPayload::Reasoning {
                id: "r-5".into(),
                summary: vec!["**Before second steer**".into()],
                content: vec![],
            }),
            Some("Before second steer"),
        ),
        (complete(user_message("steer-2")), None),
    ] {
        sender.send_server_notification(event).await;
        check(expected).await?;
    }
    for waiting in [true, false, true] {
        sender
            .publish_live_activity(&LiveActivityEvent::RetryWait { waiting })
            .await;
        let active_flags = if waiting {
            vec![ThreadActiveFlag::WaitingOnRetry]
        } else {
            vec![]
        };
        assert_eq!(
            watch.loaded_status_for_thread(&id).await,
            codex_app_server_protocol::ThreadStatus::Active { active_flags }
        );
    }
    watch.note_turn_interrupted(&id).await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Idle
    );
    thread.shutdown_and_wait().await?;
    Ok(())
}

#[test]
fn code_mode_draft_action_recognizes_tools_and_fs_helpers() {
    for (source, expected) in [
        (
            "await tools.wait_for({ after: '5m' })",
            Some("Preparing to wait"),
        ),
        (
            "await tools.exec_command({ cmd: 'ls' })",
            Some("Preparing a command"),
        ),
        ("await fs.readFile('a.rs')", Some("Reading files")),
        ("await fs.writeFile('a.rs', 'ok')", Some("Preparing edits")),
        ("await fs.rm('a.rs')", Some("Preparing edits")),
        (
            "await utils.replaceFile('a.rs', 'a', 'b')",
            Some("Preparing edits"),
        ),
        (
            "await utils.updateJson('a.json', x => x)",
            Some("Preparing edits"),
        ),
        (
            "await tools.spawn_agent({ prompt: 'hi' })",
            Some("Spawning an agent"),
        ),
        (
            "await tools.mcp__devbox__exec({ code: '' })",
            Some("Calling an MCP tool"),
        ),
        (
            "await tools['wait_for']({ session_ids: [1] })",
            Some("Preparing to wait"),
        ),
        ("await fs[\"readFile\"]('a.rs')", Some("Reading files")),
        (
            "await fs.readFile('a.rs'); await utils.replaceFile('a.rs', 'x', 'y');",
            Some("Preparing edits"),
        ),
        (
            "// tools.wait_for()\n/* utils.replaceFile() */\nconst s = 'fs.writeFile()';",
            None,
        ),
        ("await obj.tools.exec_command()", None),
        ("await tools.wait_for", None),
        ("tools.web__run({})", Some("Searching the web")),
        (
            "tools.collaboration__wait_agent({})",
            Some("Waiting for agents"),
        ),
        ("tools.exec_command({}); tools.unknown_helper(", None),
        ("await tools.unknown_helper({ a: 1 })", None),
        (
            "text(ui.help())",
            Some("Checking visualization capabilities"),
        ),
        (
            "text(ui.help(\"table\"))",
            Some("Checking visualization capabilities"),
        ),
    ] {
        let mut draft = DraftActivity::default();
        for ch in source.chars() {
            draft.append(ch.encode_utf8(&mut [0; 4]));
        }
        assert_eq!(draft.call_label, expected, "source: {source}");
    }
}

#[test]
fn streamed_calls_advance_past_earlier_arguments() {
    let mut draft = DraftActivity::default();
    let mut scanned = 0;
    for _ in 0..256 {
        for delta in ["await fs.readFile(", "'tools.wait_for("] {
            let start = draft.scan_from;
            draft.append(delta);
            scanned += draft.source.len() - start;
            assert_eq!(draft.call_label, Some("Reading files"));
        }
        draft.append(")', 'utf8'); ");
    }
    // Each argument can be scanned twice when a quoted parenthesis
    // arrives before the closing quote. Earlier calls should stay retired.
    assert!(scanned <= 2 * draft.source.len());
}

#[tokio::test]
async fn retry_wait_status_clears_on_wait_end_and_turn_completed() -> anyhow::Result<()> {
    use crate::outgoing_message::OutgoingMessageSender;
    use crate::outgoing_message::ThreadScopedOutgoingMessageSender;
    use crate::thread_state::ThreadStateManager;
    use codex_app_server_protocol::Turn;
    use codex_app_server_protocol::TurnCompletedNotification;
    use codex_app_server_protocol::TurnItemsView;
    use codex_app_server_protocol::TurnStatus;

    let home = tempfile::TempDir::new()?;
    let config = core_test_support::load_default_config_for_test(&home).await;
    let manager = Arc::new(
        codex_core::test_support::thread_manager_with_models_provider_and_home(
            codex_login::CodexAuth::create_dummy_chatgpt_auth_for_testing(),
            config.model_provider.clone(),
            config.codex_home.to_path_buf(),
            Arc::new(codex_exec_server::EnvironmentManager::default_for_tests()),
        ),
    );
    let codex_core::NewThread {
        thread_id, thread, ..
    } = manager
        .start_thread(codex_core::StartThreadOptions::new(config))
        .await?;
    let id = thread_id.to_string();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let outgoing = Arc::new(OutgoingMessageSender::new(tx));
    let subscriptions = ThreadStateManager::new();
    outgoing.bind_families(Arc::downgrade(&manager), subscriptions.clone());
    let watch = ThreadWatchManager::new();
    watch.note_turn_started(&id).await;
    let mut sender = ThreadScopedOutgoingMessageSender::new(outgoing, vec![], thread_id);
    sender.family_activity = Some(FamilyActivity::new(
        Arc::downgrade(&thread),
        thread_id,
        watch.clone(),
    ));

    sender
        .publish_live_activity(&LiveActivityEvent::RetryWait { waiting: true })
        .await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![codex_app_server_protocol::ThreadActiveFlag::WaitingOnRetry],
        }
    );

    sender
        .publish_live_activity(&LiveActivityEvent::RetryWait { waiting: false })
        .await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![],
        }
    );

    // Re-enter retry wait and verify TurnCompleted clears the work wait flag.
    sender
        .publish_live_activity(&LiveActivityEvent::RetryWait { waiting: true })
        .await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![codex_app_server_protocol::ThreadActiveFlag::WaitingOnRetry],
        }
    );
    sender
        .send_server_notification(ServerNotification::TurnCompleted(
            TurnCompletedNotification {
                thread_id: id.clone(),
                turn: Turn {
                    id: "turn-1".into(),
                    items: vec![],
                    status: TurnStatus::Completed,
                    error: None,
                    started_at: None,
                    completed_at: None,
                    duration_ms: None,
                    items_view: TurnItemsView::Full,
                    root_turn_id: None,
                },
            },
        ))
        .await;
    assert_eq!(
        watch.loaded_status_for_thread(&id).await,
        codex_app_server_protocol::ThreadStatus::Active {
            active_flags: vec![],
        }
    );

    thread.shutdown_and_wait().await?;
    Ok(())
}
