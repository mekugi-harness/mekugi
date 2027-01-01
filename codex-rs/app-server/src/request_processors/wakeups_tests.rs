use super::super::thread_lifecycle::listener_shutdown_tests::test_processor;
use super::*;
use codex_core::StartIfIdleSubmission;
use codex_protocol::protocol::EventMsg;
use core_test_support::responses;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn schedule_wakeup_from_js_defers_busy_turn_then_resumes_once() -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let db = test.codex.state_db().expect("saved thread");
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
                r#"const wake = ALL_TOOLS.find(t => t.name === "wait_for");
if (!(wake.signature ?? wake.description).includes("wait_for(")) throw Error("missing signature");
text(await tools.wait_for({after:"24h", reason:"I'll check SSD metrics."}))"#,
            ),
            responses::ev_completed("schedule"),
        ]),
    )
    .await;
    let receipt = responses::mount_sse_once(&server, responses::sse_completed("scheduled")).await;
    test.start_text_turn("Check the SSD in 24 hours").await?;
    wait_for_event(&test.codex, is_scheduled_receipt).await;
    assert!(receipt.requests().is_empty());
    test.submit_text_turn("Tell me what you are waiting for")
        .await?;
    let request = initial.single_request().body_json();
    let exec = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "exec")
        .unwrap();
    let description = exec["description"].as_str().unwrap();
    let (_, wakeup) = description.split_once("### `wait_for`\n").unwrap();
    assert!(
        wakeup
            .lines()
            .next()
            .is_some_and(|line| !line.trim().is_empty())
    );
    assert!(!description.contains("schedule_wakeup"));
    assert!(!description.contains("wait_command"));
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
    let receipt: serde_json::Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("steered wait output: {output}: {error}"));
    assert_eq!(receipt["wake_reason"], "steered");
    let id = receipt["id"].as_str().unwrap();
    uuid::Uuid::parse_str(id)?;
    let at = chrono::DateTime::parse_from_rfc3339(receipt["at"].as_str().unwrap())?;
    assert!(changes.has_changed()?);
    changes.borrow_and_update();
    let due = db.next_wakeup_ms().await?.expect("persisted alarm");
    assert_eq!(due, at.timestamp_millis());
    assert!(due > Utc::now().timestamp_millis());

    let admission = TurnAdmission::default();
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
    processor.deliver_next_wakeup(&db, due, &admission).await?;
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
    let draining = TurnAdmission::default();
    draining.begin_drain();
    processor.deliver_next_wakeup(&db, retry, &draining).await?;
    assert!(wake.requests().is_empty());
    let retry = db.next_wakeup_ms().await?.expect("deferred during drain");
    processor
        .deliver_next_wakeup(&db, retry, &admission)
        .await?;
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
                assert_eq!(data["reason"], "I'll check SSD metrics.");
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
    processor
        .deliver_next_wakeup(&db, retry, &admission)
        .await?;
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

fn is_scheduled_receipt(ev: &EventMsg) -> bool {
    matches!(ev, EventMsg::ItemCompleted(event)
        if matches!(&event.item, codex_protocol::items::TurnItem::FunctionCallOutput(item)
            if item.name == "schedule_wakeup"))
}

#[tokio::test]
async fn saved_one_off_can_collect_commands_but_not_schedule_a_reminder() -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let mut test = test_codex().build_with_auto_env(&server).await?;
    let db = test.codex.state_db().expect("saved thread");
    let _changes = db.subscribe_wakeups();
    responses::mount_sse_once(&server, responses::sse_completed("parent")).await;
    test.submit_text_turn("Start a main conversation").await?;
    test.codex.flush_rollout().await?;
    let mut options = codex_core::StartThreadOptions::new(test.config.clone());
    options.thread_source = Some(codex_protocol::protocol::ThreadSource::Feature(
        "mekugi_side".into(),
    ));
    let fork = test
        .thread_manager
        .fork_legacy_thread(
            codex_core::ForkSnapshot::Interrupted,
            options,
            test.codex.rollout_path().expect("main rollout"),
        )
        .await?;
    test.codex = fork.thread;
    test.session_configured = fork.session_configured;
    assert!(test.codex.state_db().is_some());
    responses::mount_sse_once(
        &server,
        responses::sse(vec![
            responses::ev_custom_tool_call(
                "try-waits",
                "exec",
                r#"
text((await tools.wait_for({})).wake_reason);
try { await tools.wait_for({after:"1d"}) } catch { text("rejected") }
"#,
            ),
            responses::ev_completed("try"),
        ]),
    )
    .await;
    let continuation = responses::mount_sse_once(&server, responses::sse_completed("done")).await;
    test.start_text_turn("Check for pending work").await?;
    wait_for_event(&test.codex, |ev| {
        matches!(ev, EventMsg::TurnComplete(_)) || is_scheduled_receipt(ev)
    })
    .await;
    assert_eq!(db.next_wakeup_ms().await?, None);
    let output = continuation
        .single_request()
        .custom_tool_call_output("try-waits")
        .to_string();
    assert!(
        output.contains("completed") && output.contains("rejected"),
        "{output}"
    );
    Ok(())
}

// As in upstream's sleep test, multiple provider requests share one TurnStart.
// Drive the real daemon claim path without waiting a day of wall time.
#[test_case::test_case(false; "open")]
#[test_case::test_case(true; "draining")]
#[tokio::test]
async fn reminder_resumes_in_the_original_turn_once(draining: bool) -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let db = test.codex.state_db().expect("saved thread");
    let (mut processor, _outgoing) = test_processor(&test).await?;
    processor.state_db = Some(Arc::clone(&db));
    let _changes = db.subscribe_wakeups();
    responses::mount_sse_once(
        &server,
        responses::sse(vec![
            responses::ev_response_created("wait"),
            responses::ev_custom_tool_call(
                "timer",
                "exec",
                r#"text(await tools.wait_for({after:"1d", reason:"I'll compare SSD writes."}))"#,
            ),
            responses::ev_completed("wait"),
        ]),
    )
    .await;
    let continuation = responses::mount_sse_once(&server, responses::sse_completed("awake")).await;
    test.start_text_turn("Compare SSD writes tomorrow").await?;
    let started = wait_for_event_match(&test.codex, |ev| match ev {
        EventMsg::TurnStarted(ev) => Some(ev.turn_id.clone()),
        _ => None,
    })
    .await;
    wait_for_event(&test.codex, is_scheduled_receipt).await;
    let due = db.next_wakeup_ms().await?.expect("saved reminder");
    let admission = TurnAdmission::default();
    if draining {
        admission.begin_drain();
    }
    processor
        .deliver_next_wakeup(&db, due - 1, &admission)
        .await?;
    assert!(test.codex.has_active_turn().await);
    assert!(continuation.requests().is_empty());
    processor.deliver_next_wakeup(&db, due, &admission).await?;
    let completed = wait_for_event_match(&test.codex, |ev| match ev {
        EventMsg::TurnComplete(ev) => Some(ev.turn_id.clone()),
        _ => None,
    })
    .await;
    assert_eq!(started, completed);
    assert_eq!(db.next_wakeup_ms().await?, None);
    processor
        .deliver_next_wakeup(&db, due + 1, &admission)
        .await?;
    let request = continuation.single_request();
    assert!(!request.has_content_kinds(&["scheduled_wakeup.internal_context"]));
    assert!(
        request
            .custom_tool_call_output("timer")
            .to_string()
            .contains("wait_elapsed")
    );
    processor.skills_watcher.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test_case::test_case(false; "completion")]
#[test_case::test_case(true; "steering then collection")]
#[tokio::test]
async fn timed_command_resumes_the_active_turn_without_an_alarm(steer: bool) -> anyhow::Result<()> {
    let server = wiremock::MockServer::start().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let db = test.codex.state_db().expect("saved thread");
    let _changes = db.subscribe_wakeups();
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
const r = await tools.wait_for({session_ids:[job.session_id], after:"1h"});
if (r.pending.length) store("pending", r.pending[0].session_id);
text([r.wake_reason, r.results[0]?.output]);
"#,
            ),
            responses::ev_completed("launch"),
        ]),
    )
    .await;
    let after_steer = if steer {
        Some(
            responses::mount_sse_once(
                &server,
                responses::sse(vec![
                    responses::ev_custom_tool_call(
                        "collect",
                        "exec",
                        r#"
const r = await tools.wait_for({session_ids:[load("pending")], after:"1h"});
text([r.wake_reason, r.results[0].output]);"#,
                    ),
                    responses::ev_completed("collect"),
                ]),
            )
            .await,
        )
    } else {
        None
    };
    let continuation = responses::mount_sse_once(&server, responses::sse_completed("done")).await;
    test.start_text_turn("Run the benchmark and check the results")
        .await?;
    let started = wait_for_event_match(&test.codex, |ev| match ev {
        EventMsg::TurnStarted(ev) => Some(ev.turn_id.clone()),
        _ => None,
    })
    .await;
    let waiting = |ev: &EventMsg| {
        matches!(
            ev,
            EventMsg::LiveActivity(codex_protocol::protocol::LiveActivityEvent::Started {
                kind: codex_protocol::protocol::LiveActivityKind::CommandWait,
                ..
            })
        )
    };
    wait_for_event(&test.codex, waiting).await;
    assert_eq!(db.next_wakeup_ms().await?, None);
    if steer {
        test.start_text_turn("Keep the command running and collect its result")
            .await?;
        // Exiting between the waits would correctly produce an unattended notice.
        wait_for_event(&test.codex, waiting).await;
    }
    assert!(test.codex.has_active_turn().await);
    assert!(continuation.requests().is_empty());
    std::fs::write(test.workspace_path("release"), "")?;
    let completed = wait_for_event_match(&test.codex, |ev| match ev {
        EventMsg::TurnComplete(ev) => Some(ev.turn_id.clone()),
        _ => None,
    })
    .await;
    assert_eq!(started, completed);
    assert_eq!(db.next_wakeup_ms().await?, None);
    let request = continuation.single_request();
    let call_id = if let Some(after_steer) = after_steer {
        let steered = after_steer.single_request();
        assert!(steered.body_contains_text("Keep the command running"));
        let output = steered.custom_tool_call_output("launch").to_string();
        assert!(output.contains("steered"), "{output}");
        "collect"
    } else {
        "launch"
    };
    let output = request.custom_tool_call_output(call_id).to_string();
    assert!(
        output.contains("completed") && output.contains("command-ready"),
        "{output}"
    );
    assert!(
        !request
            .message_input_texts("user")
            .iter()
            .any(|text| text.contains("command-ready"))
    );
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
    let db = test.codex.state_db().expect("saved thread");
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
    let db = test.codex.state_db().expect("saved thread");
    let subscription = db.subscribe_wakeups();
    if upcoming {
        // Shut down with a real live waiter, not just a row owned by an idle thread.
        responses::mount_sse_once(
            &server,
            responses::sse(vec![
                responses::ev_custom_tool_call(
                    "alarm",
                    "exec",
                    r#"text(await tools.wait_for({after:"25s"}))"#,
                ),
                responses::ev_completed("waiting"),
            ]),
        )
        .await;
        test.start_text_turn("check back once").await?;
        wait_for_event(&test.codex, is_scheduled_receipt).await;
    } else {
        responses::mount_sse_once(&server, responses::sse_completed("original")).await;
        test.submit_text_turn("check back once").await?;
    }
    let scope = test.codex.config_snapshot().await.wakeup_scope();
    tokio::fs::write(
        test.config.codex_home.join("config.toml"),
        format!(
            "openai_base_url = '{0}/v1'\nchatgpt_base_url = '{0}'\nmodel = 'gpt-5.5'\n",
            server.uri()
        ),
    )
    .await?;
    let wake = responses::mount_sse_once(&server, responses::sse_completed("woke")).await;
    if !upcoming {
        db.schedule_wakeup(id, 1, None, &scope).await?;
    }
    let deadline = db.next_wakeup_ms().await?.expect("registered alarm");
    drop(subscription);
    tokio::time::timeout(Duration::from_secs(10), test.codex.shutdown_and_wait()).await??;
    assert!(wake.requests().is_empty());
    assert_eq!(db.next_wakeup_ms().await?, Some(deadline));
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
