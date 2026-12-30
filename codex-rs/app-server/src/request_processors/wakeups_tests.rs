use super::super::thread_lifecycle::listener_shutdown_tests::test_processor;
use super::*;
use codex_protocol::protocol::EventMsg;
use codex_thread_store::LocalThreadStore;
use core_test_support::responses;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn schedule_wakeup_from_js_defers_busy_turn_then_resumes_once() -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let db = test
        .thread_store
        .as_any()
        .downcast_ref::<LocalThreadStore>()
        .unwrap()
        .state_db()
        .await
        .unwrap();
    let (mut processor, _outgoing) = test_processor(&test).await?;
    processor.state_db = Some(Arc::clone(&db));
    let features = Arc::new(std::sync::Mutex::new(
        crate::feature_use::FeatureUse::default(),
    ));
    let recorder = Arc::clone(&features);
    assert!(test.codex.install_feature_use_recorder(
        move |thread, fact| recorder.lock().unwrap().record(thread.to_string(), fact),
        |_| Default::default(),
    ));
    let mut changes = db.subscribe_wakeups();
    let initial = responses::mount_sse_once(
        &server,
        responses::sse(vec![
            responses::ev_response_created("schedule"),
            responses::ev_custom_tool_call(
                "alarm",
                "exec",
                r#"const wake = ALL_TOOLS.find(t => t.name === "schedule_wakeup");
if (!(wake.signature ?? wake.description).includes("schedule_wakeup(")) throw Error("missing signature");
text(await tools.schedule_wakeup({after:"24h", reason:"SSD metrics"}))"#,
            ),
            responses::ev_completed("schedule"),
        ]),
    )
    .await;
    let receipt = responses::mount_sse_once(&server, responses::sse_completed("scheduled")).await;
    test.submit_text_turn("Check the SSD in 24 hours").await?;
    let request = initial.single_request().body_json();
    let exec = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "exec")
        .unwrap();
    let description = exec["description"].as_str().unwrap();
    let (_, wakeup) = description.split_once("### `schedule_wakeup`\n").unwrap();
    assert!(
        wakeup
            .lines()
            .next()
            .is_some_and(|line| !line.trim().is_empty())
    );
    assert!(!description.contains("schedule_wakeup("));
    let output = receipt.single_request().custom_tool_call_output("alarm");
    let text = output["output"]
        .as_str()
        .or_else(|| {
            output["output"]
                .as_array()?
                .iter()
                .rev()
                .find_map(|v| v["text"].as_str())
        })
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_str(text)?;
    let id = receipt["id"].as_str().unwrap();
    uuid::Uuid::parse_str(id)?;
    let at = chrono::DateTime::parse_from_rfc3339(receipt["at"].as_str().unwrap())?;
    assert!(changes.has_changed()?);
    changes.borrow_and_update();
    let due = db.next_wakeup_ms().await?.expect("persisted alarm");
    assert_eq!(due, at.timestamp_millis());
    assert!(due > Utc::now().timestamp_millis());

    let busy = responses::mount_response_once(
        &server,
        responses::sse_response(responses::sse_completed("busy"))
            .set_delay(Duration::from_secs(60)),
    )
    .await;
    test.start_text_turn("unrelated work").await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnStarted(_))).await;
    while busy.last_request().is_none() {
        tokio::task::yield_now().await;
    }
    processor.deliver_next_wakeup(&db, due).await?;
    let retry = db.next_wakeup_ms().await?.unwrap();
    assert!(retry > due);
    test.codex
        .submit(codex_protocol::protocol::Op::Interrupt)
        .await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnAborted(_))).await;
    let wake = responses::mount_sse_once(&server, responses::sse_completed("awake")).await;
    let stale = db.claim_wakeup(retry).await?.unwrap();
    db.defer_wakeup(&stale, retry).await?;
    assert!(matches!(
        test.codex.start_scheduled_wakeup(stale).await?,
        StartIfIdleSubmission::NotSubmitted { .. }
    ));
    processor.deliver_next_wakeup(&db, retry).await?;
    assert_eq!(db.next_wakeup_ms().await?, None);
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
    test.codex.flush_rollout().await?;
    let (items, _, _) =
        codex_rollout::RolloutRecorder::load_rollout_items(&test.codex.rollout_path().unwrap())
            .await?;
    let turns = codex_app_server_protocol::build_turns_from_rollout_items(&items);
    let mut receipts = Vec::new();
    for turn in turns {
        for item in turn.items {
            if let codex_app_server_protocol::ThreadItemPayload::FunctionCallOutput {
                id: item_id,
                name,
                output: codex_protocol::models::FunctionCallOutputBody::Text(output),
                ..
            } = item.payload
                && item_id.starts_with("wakeup:")
            {
                assert_eq!(item_id, format!("wakeup:{name}:{id}"));
                let data: serde_json::Value = serde_json::from_str(&output)?;
                assert_eq!(data["reason"], "SSD metrics");
                if name == "schedule_wakeup" {
                    assert_eq!(data["at"], receipt["at"]);
                }
                receipts.push(name);
            }
        }
    }
    assert_eq!(receipts, ["schedule_wakeup", "scheduled_wakeup"]);
    let thread = test.codex.agent_root_id().to_string();
    let counts = features.lock().unwrap().read(vec![thread.clone()]);
    assert_eq!(
        counts[&thread].invocations,
        std::collections::BTreeMap::from([("tool.schedule_wakeup".into(), 1)])
    );
    let request = wake.single_request();
    assert!(request.has_content_kinds(&["scheduled_wakeup.internal_context"]));
    assert!(
        request
            .message_input_texts("user")
            .iter()
            .any(|s| s.contains("SSD metrics") && s.contains(id))
    );
    processor.deliver_next_wakeup(&db, retry).await?;
    db.schedule_wakeup(
        test.session_configured.thread_id,
        1,
        None,
        "different scope",
    )
    .await?;
    let claim = db.claim_wakeup(1).await?.unwrap();
    assert!(test.codex.start_scheduled_wakeup(claim).await.is_err());
    assert!(!test.codex.has_active_turn().await);
    let scope = test.codex.config_snapshot().await.wakeup_scope();
    db.schedule_wakeup(test.session_configured.thread_id, 2, None, &scope)
        .await?;
    let expired = db.claim_wakeup(2).await?.unwrap();
    assert!(matches!(
        test.codex.start_scheduled_wakeup(expired).await?,
        StartIfIdleSubmission::NotSubmitted { .. }
    ));
    assert!(!test.codex.has_active_turn().await);
    processor.skills_watcher.shutdown();
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn command_completion_while_idle_is_recorded_until_the_scheduled_turn() -> anyhow::Result<()>
{
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let db = test
        .thread_store
        .as_any()
        .downcast_ref::<LocalThreadStore>()
        .unwrap()
        .state_db()
        .await
        .unwrap();
    let (mut processor, _outgoing) = test_processor(&test).await?;
    processor.state_db = Some(Arc::clone(&db));
    let changes = db.subscribe_wakeups();
    responses::mount_sse_once(
        &server,
        responses::sse(vec![
            responses::ev_response_created("launch"),
            responses::ev_custom_tool_call(
                "launch",
                "exec",
                r#"
const job = await tools.exec_command({
  cmd:"while [ ! -f release ]; do sleep .02; done; printf command-ready",
  background:true, shell:"/bin/sh", login:false, timeout_ms:30000
});
text(await tools.schedule_wakeup({after:"10m",reason:"Check command " + job.session_id}));
"#,
            ),
            responses::ev_completed("launch"),
        ]),
    )
    .await;
    let receipt = responses::mount_sse_once(&server, responses::sse_completed("scheduled")).await;
    test.submit_text_turn("Run the build and check later")
        .await?;
    let due = db.next_wakeup_ms().await?.unwrap_or_else(|| {
        panic!(
            "missing alarm: {}",
            receipt.single_request().custom_tool_call_output("launch")
        )
    });
    assert!(changes.has_changed()?);
    let wake = responses::mount_sse_once(&server, responses::sse_completed("awake")).await;
    std::fs::write(test.workspace_path("release"), "")?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            test.codex.flush_rollout().await?;
            let history = test.codex.load_history(/*include_archived*/ false).await?;
            if history.items.iter().any(|item| {
                matches!(item,
                    codex_rollout::RolloutItem::ResponseItem(envelope)
                        if envelope.metadata.as_ref().is_some_and(|m| m.background_terminal_notice)
                )
            }) {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await??;
    processor.deliver_next_wakeup(&db, due - 1).await?;
    assert!(!test.codex.has_active_turn().await);
    assert!(wake.requests().is_empty());
    assert_eq!(db.next_wakeup_ms().await?, Some(due));

    processor.deliver_next_wakeup(&db, due).await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
    assert_eq!(db.next_wakeup_ms().await?, None);
    let request = wake.single_request();
    assert!(request.has_content_kinds(&["scheduled_wakeup.internal_context"]));
    assert!(
        request
            .message_input_texts("user")
            .iter()
            .any(|text| text.contains("command_sessions") && text.contains("command-ready"))
    );
    processor.skills_watcher.shutdown();
    Ok(())
}

#[derive(Default)]
struct AdmissionGate {
    armed: std::sync::atomic::AtomicBool,
    ready: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl codex_extension_api::TurnLifecycleContributor for AdmissionGate {
    fn on_turn_start<'a>(
        &'a self,
        _: codex_extension_api::TurnStartInput<'a>,
    ) -> codex_extension_api::ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if self.armed.swap(false, std::sync::atomic::Ordering::AcqRel) {
                self.ready.notify_one();
                self.resume.notified().await;
            }
        })
    }
}

#[test_case::test_case(false; "another runner reclaimed the alarm")]
#[test_case::test_case(true; "thread archived")]
#[tokio::test]
async fn ownership_changes_during_wakeup_admission(archive: bool) -> anyhow::Result<()> {
    let gate = Arc::new(AdmissionGate::default());
    let mut extensions = codex_extension_api::ExtensionRegistryBuilder::new();
    extensions.turn_lifecycle_contributor(gate.clone());
    let server = wiremock::MockServer::start().await;
    let test = test_codex()
        .with_extensions(Arc::new(extensions.build()))
        .build_with_auto_env(&server)
        .await?;
    responses::mount_sse_once(&server, responses::sse_completed("original")).await;
    test.submit_text_turn("check back once").await?;
    let id = test.session_configured.thread_id;
    let db = test
        .thread_store
        .as_any()
        .downcast_ref::<LocalThreadStore>()
        .unwrap()
        .state_db()
        .await
        .unwrap();
    let _changes = db.subscribe_wakeups();
    let scope = test.codex.config_snapshot().await.wakeup_scope();
    let now = Utc::now().timestamp_millis();
    db.schedule_wakeup(id, now, None, &scope).await?;
    let first = db.claim_wakeup(now).await?.unwrap();
    gate.armed.store(true, std::sync::atomic::Ordering::Release);
    let start = test.codex.start_scheduled_wakeup(first);
    tokio::pin!(start);
    tokio::select! {
        _ = gate.ready.notified() => {}
        result = &mut start => panic!("missed admission gate: {result:?}"),
    }
    let replacement = if archive {
        let mut thread = db.get_thread(id).await?.unwrap();
        thread.archived_at = Some(Utc::now());
        db.upsert_thread(&thread).await?;
        None
    } else {
        let expires = db.next_wakeup_ms().await?.unwrap();
        Some(db.claim_wakeup(expires).await?.unwrap())
    };
    gate.resume.notify_one();
    assert!(matches!(
        start.await?,
        StartIfIdleSubmission::NotSubmitted { .. }
    ));
    assert!(!test.codex.has_active_turn().await);
    if let Some(alarm) = replacement {
        let wake = responses::mount_sse_once(&server, responses::sse_completed("awake")).await;
        assert!(matches!(
            test.codex.start_scheduled_wakeup(alarm).await?,
            StartIfIdleSubmission::Started { .. }
        ));
        // No post-start database write or daemon reply is needed to retire it.
        wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
        assert!(
            wake.single_request()
                .has_content_kinds(&["scheduled_wakeup.internal_context"])
        );
    }
    assert_eq!(db.next_wakeup_ms().await?, None);
    Ok(())
}

#[test_case::test_case(false; "overdue after restart")]
#[test_case::test_case(true; "prepare before deadline without claiming")]
#[tokio::test]
async fn wakeup_restores_unloaded_thread_without_a_client(upcoming: bool) -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let id = test.session_configured.thread_id;
    let db = test
        .thread_store
        .as_any()
        .downcast_ref::<LocalThreadStore>()
        .unwrap()
        .state_db()
        .await
        .unwrap();
    responses::mount_sse_once(&server, responses::sse_completed("original")).await;
    test.submit_text_turn("check back once").await?;
    let scope = test.codex.config_snapshot().await.wakeup_scope();
    tokio::fs::write(
        test.config.codex_home.join("config.toml"),
        format!(
            "openai_base_url = '{0}/v1'\nchatgpt_base_url = '{0}'\nmodel = 'gpt-5.5'\n",
            server.uri()
        ),
    )
    .await?;
    responses::mount_sse_once(&server, responses::sse_completed("woke")).await;
    let subscription = db.subscribe_wakeups();
    let deadline = if upcoming {
        Utc::now().timestamp_millis() + 25_000
    } else {
        1
    };
    db.schedule_wakeup(id, deadline, None, &scope).await?;
    drop(subscription);
    test.codex.shutdown_and_wait().await?;
    test.thread_manager.remove_thread(&id).await;
    let (mut processor, mut outgoing) = test_processor(&test).await?;
    processor.state_db = Some(Arc::clone(&db));
    let processor = Arc::new(processor);
    let mut status = processor.thread_watch_manager.subscribe(id).await;
    let (ready, restored) = oneshot::channel();
    let task = processor
        .start_wakeup_runner(TurnAdmission::default(), restored)
        .unwrap();
    // A reconnect before restoration completes sees the persisted deadline.
    db.refresh_wakeups();
    let mut ready = Some(ready);
    let mut earlier = None;
    let pending = std::collections::HashMap::from([(id.to_string(), (deadline + 999) / 1000)]);
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(envelope) = outgoing.recv().await {
            if let crate::outgoing_message::OutgoingEnvelope::Broadcast {
                message: crate::outgoing_message::OutgoingMessage::AppServerNotification(event),
            } = envelope
                && let ServerNotification::ThreadWakeupsChanged(snapshot) = event.notification
            {
                if let Some(signal) = ready.take() {
                    assert_eq!(snapshot.next_at, pending);
                    assert!(test.thread_manager.get_thread(id).await.is_err());
                    signal.send(()).unwrap();
                    if upcoming {
                        status
                            .wait_for(|s| {
                                matches!(s, codex_app_server_protocol::ThreadStatus::Idle)
                            })
                            .await
                            .unwrap();
                        let thread = test.thread_manager.get_thread(id).await.unwrap();
                        assert!(!thread.has_active_turn().await);
                        assert_eq!(db.next_wakeup_ms().await.unwrap(), Some(deadline));
                        // An earlier alarm must interrupt the wait and use the ready runtime.
                        let at = Utc::now().timestamp_millis() + 1_000;
                        earlier = Some(at);
                        db.schedule_wakeup(id, at, None, &scope).await.unwrap();
                    }
                } else if let Some(at) = earlier {
                    if snapshot.next_at == pending {
                        assert!(Utc::now().timestamp_millis() >= at);
                        assert_eq!(db.next_wakeup_ms().await.unwrap(), Some(deadline));
                        return;
                    }
                } else {
                    assert!(snapshot.next_at.is_empty());
                    return;
                }
            }
        }
        panic!("missing wake-up snapshot");
    })
    .await?;
    assert!(test.thread_manager.get_thread(id).await.is_ok());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(!db.wakeups_enabled());
    processor.clear_all_thread_listeners().await;
    processor.shutdown_threads().await;
    processor.skills_watcher.shutdown();
    Ok(())
}
