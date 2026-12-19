use super::*;
use codex_app_server_protocol::command_display;
use pretty_assertions::assert_eq;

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
async fn family_wait_activity_follows_open_items_until_the_last_wait_ends() -> anyhow::Result<()> {
    use crate::outgoing_message::ConnectionId;
    use crate::outgoing_message::OutgoingEnvelope;
    use crate::outgoing_message::OutgoingMessage;
    use crate::outgoing_message::ThreadScopedOutgoingMessageSender;
    use crate::thread_state::ThreadStateManager;
    use codex_app_server_protocol::CollabAgentToolCallStatus::*;
    use codex_app_server_protocol::ItemCompletedNotification;
    use codex_app_server_protocol::ItemStartedNotification;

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
    sender.family_activity = Some(FamilyActivity::new(Arc::downgrade(&thread), thread_id));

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
    let mut previous = None;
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
    ] {
        sender.clone().send_server_notification(event).await;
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
    }
    thread.shutdown_and_wait().await?;
    Ok(())
}
