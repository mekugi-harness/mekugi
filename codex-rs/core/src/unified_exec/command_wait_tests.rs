use super::*;
use codex_exec_server::ExecOutputStream;
use codex_exec_server::WriteStatus;
use codex_tools::ToolOutput;
use codex_tools::ToolPayload;
use pretty_assertions::assert_eq;
use serde_json::Value;
use std::sync::Arc;

async fn terminal(id: i32, interactive: bool) -> TerminalSession {
    let mut process =
        super::super::process_tests::remote_process(WriteStatus::Accepted, None).await;
    process.interactive = interactive;
    TerminalSession {
        process_id: id,
        process: Arc::new(process),
        call_id: format!("command-{id}"),
        hook_command: "build".into(),
        tool_cwd: None,
        environment_id: "test".into(),
    }
}

async fn append(t: &TerminalSession, bytes: &[u8]) {
    t.process
        .output_handles()
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, bytes);
}

async fn wait(selected: Vec<TerminalSession>) -> Value {
    let output = observe(
        selected,
        None,
        &CancellationToken::new(),
        Instant::now(),
        None,
    )
    .await
    .code_mode_result(&ToolPayload::Function {
        arguments: "{}".into(),
    })
    .into_json();
    let codex_tools::ToolSpec::Function(wait) =
        crate::tools::handlers::shell_spec::create_wait_for_tool(
            crate::tools::handlers::WaitForHandler::Commands,
        )
    else {
        panic!("wait_for must be a function")
    };
    core_test_support::validate_tool_schema(&wait.output_schema.unwrap().into_value(), &output)
        .unwrap();
    output
}

async fn complete(t: &TerminalSession, decision: Result<(), String>) {
    t.process.terminate_confirmed().await.expect("exit");
    t.completion_for_review().await;
    t.completion_review().set(decision).expect("first review");
    t.process.finished.send_replace(true);
}

#[tokio::test(start_paused = true)]
async fn silence_requires_a_full_wait_interval_and_rearms_only_on_output() {
    let t = terminal(1, false).await;
    append(&t, b"starting").await;
    tokio::time::advance(Duration::from_secs(400)).await;
    let first = wait(vec![t.clone()]).await;
    assert_eq!(first["wake_reason"], "output_idle");
    assert_eq!(first["waited_ms"], 120000);
    assert_eq!(first["results"], json!([]));
    assert_eq!(first["pending"][0]["output_tail"], "starting");
    let again = wait(vec![t.clone()]).await;
    assert_eq!(again["wake_reason"], "wait_elapsed");
    assert_eq!(again["waited_ms"], 300000);
    assert!(again["pending"][0].get("output_tail").is_none());

    let next = wait(vec![t.clone()]);
    tokio::pin!(next);
    assert!(futures::poll!(&mut next).is_pending());
    tokio::time::advance(Duration::from_secs(30)).await;
    append(&t, b" again").await;
    assert!(futures::poll!(&mut next).is_pending());
    let next = next.await;
    assert_eq!(next["wake_reason"], "output_idle");
    assert_eq!(next["waited_ms"], 150000);
    assert_eq!(
        t.process
            .output_handles()
            .output_buffer
            .lock()
            .await
            .pending
            .to_bytes(),
        b"starting again"
    );
    assert!(!t.process.has_exited());
}

#[tokio::test(start_paused = true)]
async fn foreground_silence_is_observed_and_pty_batches_wake_once() {
    let t = terminal(1, false).await;
    let pty = terminal(2, true).await;
    tokio::time::advance(Duration::from_secs(300)).await;
    t.process.activity.foreground_handoff(t.process.started_at);
    let batch = wait(vec![pty.clone(), t.clone()]);
    tokio::pin!(batch);
    assert!(futures::poll!(&mut batch).is_pending());
    append(&pty, b"prompt").await;
    assert!(futures::poll!(&mut batch).is_pending());
    pty.process.activity.terminal_batch();
    let batch = batch.await;
    assert_eq!(batch["wake_reason"], "interactive_output");
    assert_eq!(batch["pending"][0]["status"], "interactive");
    assert_eq!(batch["pending"][0]["output_tail"], "prompt");
    let next = wait(vec![t, pty]).await;
    assert_eq!(next["wake_reason"], "wait_elapsed");
    assert_eq!(next["waited_ms"], 300000);
    assert!(next["pending"][1].get("output_tail").is_none());
}

#[tokio::test(start_paused = true)]
async fn explicit_wait_ignores_silence_and_returns_partial_results_at_deadline() {
    let done = terminal(1, false).await;
    let running = terminal(2, false).await;
    let start = Instant::now();
    let steer = CancellationToken::new();
    let observed = observe(
        vec![done.clone(), running],
        None,
        &steer,
        start,
        Some(start + Duration::from_secs(3600)),
    );
    tokio::pin!(observed);
    assert!(futures::poll!(&mut observed).is_pending());
    tokio::time::advance(Duration::from_secs(600)).await;
    done.process.mark_timed_out();
    complete(&done, Ok(())).await;
    assert!(futures::poll!(&mut observed).is_pending());
    let reply = observed
        .await
        .code_mode_result(&ToolPayload::Function {
            arguments: "{}".into(),
        })
        .into_json();
    assert_eq!(reply["wake_reason"], "wait_elapsed");
    assert_eq!(reply["waited_ms"], 3600000);
    assert_eq!(reply["results"][0]["session_id"], 1);
    assert_eq!(reply["pending"][0]["session_id"], 2);
}

#[tokio::test(start_paused = true)]
async fn all_keeps_absolute_deadline_and_partitions_partial_results_in_order() {
    let running = terminal(3, false).await;
    let blocked = terminal(2, false).await;
    let done = terminal(1, false).await;
    let exiting = terminal(4, false).await;
    append(&exiting, b"not yet reviewed").await;
    exiting.process.terminate_confirmed().await.expect("exit");
    append(&blocked, b"blocked").await;
    append(&done, b"done").await;
    let all = wait(vec![
        running.clone(),
        blocked.clone(),
        done.clone(),
        exiting,
    ]);
    tokio::pin!(all);
    assert!(futures::poll!(&mut all).is_pending());
    for i in 1..=3 {
        tokio::time::advance(Duration::from_secs(99)).await;
        append(&running, b"progress").await;
        if i == 1 {
            complete(&done, Ok(())).await;
        } else if i == 2 {
            blocked.process.mark_timed_out();
            complete(&blocked, Err("hook".into())).await;
        }
        assert!(futures::poll!(&mut all).is_pending());
    }
    let all = all.await;
    assert_eq!(all["wake_reason"], "wait_elapsed");
    assert_eq!(all["waited_ms"], 300000);
    assert_eq!(
        all["results"][0],
        json!({
            "session_id":2, "status":"completed", "event_call_id":"command-2", "result_blocked":true
        })
    );
    assert_eq!(all["results"][1]["output"], "done");
    assert_eq!(all["pending"][0]["session_id"], 3);
    assert_eq!(all["pending"][1]["session_id"], 4);
    assert_eq!(all["pending"][1]["status"], "finalizing");
    assert!(all["pending"][1].get("output_tail").is_none());
    assert!(all["pending"][1].get("log_path").is_none());
}

#[tokio::test(start_paused = true)]
async fn wider_wait_uses_reviewed_snapshot_without_reopening_output() {
    let mut t = terminal(1, false).await;
    Arc::get_mut(&mut t.process).unwrap().max_output_tokens = Some(1);
    append(&t, b"review-marker tail").await;
    complete(&t, Ok(())).await;
    let review = t.completion_for_review().await.completed_command_response();
    assert_eq!(review, Some(json!("review-marker tail")));
    // Readiness must also cover rendering, even if a writer holds the log.
    let _guard = t.process.output_handles().output_buffer.lock().await;
    let result = futures::FutureExt::now_or_never(wait(vec![t.clone()])).expect("ready");
    assert_eq!(result["results"][0]["output"], "review-marker tail");
    assert_eq!(t.reviewed_value(1)["output"], "tail");
}

#[tokio::test(start_paused = true)]
async fn ready_result_wins_watchdog_and_cancelled_delivery_releases_claim() {
    let t = terminal(1, true).await;
    let steer = CancellationToken::new();
    let observation = observe(vec![t.clone()], None, &steer, Instant::now(), None);
    tokio::pin!(observation);
    assert!(futures::poll!(&mut observation).is_pending());
    tokio::time::advance(Duration::from_secs(300)).await;
    complete(&t, Ok(())).await;
    let reply = observation.await;
    let hook = reply
        .post_tool_use_response(
            "wait",
            &ToolPayload::Function {
                arguments: "{}".into(),
            },
        )
        .expect("hook result");
    assert_eq!(hook["wake_reason"], "completed");
    assert_eq!(t.process.finished.receiver_count(), 0);
    let delivery = t.process.delivery.collected();
    tokio::pin!(delivery);
    assert!(futures::poll!(&mut delivery).is_pending());
    drop(reply);
    assert!(!delivery.await);
    let reread = wait(vec![t.clone()]).await;
    assert_eq!(reread["results"][0]["session_id"], 1);
    assert!(t.process.delivery.collected().await);
}

#[tokio::test(start_paused = true)]
async fn steer_skips_tails_and_combined_preview_is_bounded() {
    let mut sessions = Vec::new();
    for id in 1..=5 {
        let t = terminal(id, false).await;
        append(&t, &[b'a'; 2048]).await;
        sessions.push(t);
    }
    let steer = CancellationToken::new();
    let start = Instant::now();
    let observed = observe(sessions.clone(), None, &steer, start, None);
    tokio::pin!(observed);
    assert!(futures::poll!(&mut observed).is_pending());
    steer.cancel();
    let reply = observed
        .await
        .code_mode_result(&ToolPayload::Function {
            arguments: "{}".into(),
        })
        .into_json();
    assert_eq!(reply["wake_reason"], "steered");
    assert!(reply["pending"][0].get("output_tail").is_none());
    let reply = wait(sessions.clone()).await;
    let sizes = reply["pending"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["output_tail"].as_str().map_or(0, str::len))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [1024, 1024, 1024, 1024, 0]);
    let next = wait(sessions).await;
    assert_eq!(next["wake_reason"], "wait_elapsed");
    assert_eq!(next["pending"][4]["output_tail"], "a".repeat(1024));
}
