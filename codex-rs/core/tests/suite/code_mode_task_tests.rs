//! End-to-end tests for native Main task lifecycle, persistence, recovery, fork isolation, and stop gates.

use super::*;
use codex_core::ForkSnapshot;
use codex_core::NewThread;
use codex_protocol::protocol::EventMsg;
use codex_protocol::user_input::UserInput;
use core_test_support::responses::mount_sse_sequence;
use pretty_assertions::assert_eq;

fn task_test_builder() -> TestCodexBuilder {
    test_codex()
        .with_config(|config| {
            config.features.enable(Feature::CodeMode).unwrap();
            config.features.enable(Feature::CodeModeHost).unwrap();
            let _ = config.features.disable(Feature::CodexHooks);
        })
        .with_model("gpt-5.1-codex")
}

fn sse_exec(resp_id: &str, call_id: &str, js: &str) -> String {
    sse(vec![
        ev_response_created(resp_id),
        ev_custom_tool_call(call_id, "exec", js),
        ev_completed(resp_id),
    ])
}

fn sse_msg(resp_id: &str, msg_id: &str, text: &str) -> String {
    sse(vec![
        ev_response_created(resp_id),
        ev_assistant_message(msg_id, text),
        ev_completed(resp_id),
    ])
}

fn parse_last_json_output(req: &ResponsesRequest, call_id: &str) -> Result<Value> {
    let items = custom_tool_output_items(req, call_id);
    let text = items
        .iter()
        .rev()
        .find_map(|item| item.get("text").and_then(Value::as_str))
        .expect("custom tool output text");
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(text);
    Ok(serde_json::from_str(line)?)
}

fn request_contains_developer_text(req: &ResponsesRequest, needle: &str) -> bool {
    req.input().iter().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("message")
            && item.get("role").and_then(Value::as_str) == Some("developer")
            && item
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part.get("text")
                            .and_then(Value::as_str)
                            .is_some_and(|text| text.contains(needle))
                    })
                })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_lifecycle_invalid_call_and_stop_gate_enforces_unfinished_task() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let test = builder.build(&server).await?;

    // Turn 1: quick question without a task stops normally in 1 model call.
    let quick_mock =
        mount_sse_sequence(&server, vec![sse_msg("resp-quick", "msg-quick", "42")]).await;

    test.submit_turn("What is 6 * 7?").await?;
    let quick_requests = quick_mock.requests();
    assert_eq!(quick_requests.len(), 1);
    let tool_names: Vec<String> = quick_requests[0]
        .body_json()
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert!(
        !tool_names.iter().any(|name| name.contains("task")),
        "must not expose any new top-level task tool: {tool_names:?}"
    );

    // Turn 2: start task, verify invalid update preserves state, attempt premature stop,
    // verify native stop gate continues in-turn without external hooks, then complete.
    let start_and_invalid_js = r#"
const started = await task.start({
  title: "Implement native task ledger",
  note: "Starting implementation",
  constraints: ["Keep scope to MEKUGI-1003"],
  items: [
    { id: "impl", outcome: "Wire task API", source: "user", status: "active" },
    { id: "test", outcome: "Verify stop gate", source: "user", status: "pending" },
  ],
});
let errMsg = null;
try {
  await task.update({
    upsert_items: [{ id: "impl", outcome: "Wire task API", source: "user", status: "done" }],
  });
} catch (e) {
  errMsg = String(e);
}
const afterInvalid = await task.get();
text(JSON.stringify({ rev: started.revision, errMsg, afterRev: afterInvalid.revision, afterStatus: afterInvalid.items[0].status }));
"#;
    let complete_js = r#"
const done = await task.complete({
  note: "All items verified",
  upsert_items: [
    { id: "impl", outcome: "Wire task API", source: "user", status: "done", evidence: "cargo check passed" },
    { id: "test", outcome: "Verify stop gate", source: "user", status: "done", evidence: "stop gate fired and resumed" },
  ],
});
text(JSON.stringify({ rev: done.revision, status: done.status }));
"#;

    let task_mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-1", "call-start", start_and_invalid_js),
            sse_msg("resp-2", "msg-premature", "Trying to stop early"),
            sse_exec("resp-3", "call-complete", complete_js),
            sse_msg("resp-4", "msg-final", "Task completed."),
        ],
    )
    .await;

    test.submit_turn("Implement and verify the native task ledger")
        .await?;

    let reqs = task_mock.requests();
    assert_eq!(
        reqs.len(),
        4,
        "expected start -> premature stop continuation -> complete -> final"
    );

    // Verify start + invalid call rejection preserved revision 1 and active status.
    let parsed = parse_last_json_output(&reqs[1], "call-start")?;
    assert_eq!(parsed["rev"], 1);
    assert_eq!(parsed["afterRev"], 1);
    assert_eq!(parsed["afterStatus"], "active");
    assert!(
        parsed["errMsg"]
            .as_str()
            .unwrap_or_default()
            .contains("evidence"),
        "expected validation error about missing evidence: {parsed}"
    );

    // Verify native stop gate injected continuation prompt before resp-3.
    assert!(
        request_contains_developer_text(&reqs[2], "Native task ledger still has unfinished work"),
        "expected native stop-gate developer continuation prompt after premature stop"
    );

    // Verify completion output.
    let done_parsed = parse_last_json_output(&reqs[3], "call-complete")?;
    assert_eq!(done_parsed["rev"], 2);
    assert_eq!(done_parsed["status"], "completed");

    // Verify rollout persisted task_state items.
    let rollout_path = test
        .session_configured
        .rollout_path
        .clone()
        .expect("rollout path");
    let rollout_text = fs::read_to_string(&rollout_path)?;
    assert!(rollout_text.contains("\"type\":\"task_state\""));
    assert!(rollout_text.contains("\"transition\":\"started\""));
    assert!(rollout_text.contains("\"transition\":\"completed\""));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_blocked_stop_and_cold_resume_recovery() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let test = builder.build(&server).await?;

    let block_js = r#"
await task.start({
  title: "Deploy release",
  note: "Waiting on credentials",
  resume_context: "Resume once PROD_TOKEN is provided",
  items: [{ id: "deploy", outcome: "Run deploy script", source: "user", status: "active" }],
});
await task.update({
  status: "blocked",
  note: "Blocked on missing PROD_TOKEN",
  upsert_items: [{ id: "deploy", outcome: "Run deploy script", source: "user", status: "blocked", evidence: "PROD_TOKEN env var unset" }],
});
text("blocked");
"#;

    let turn1_mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-b1", "call-block", block_js),
            sse_msg("resp-b2", "msg-b2", "Blocked on PROD_TOKEN."),
        ],
    )
    .await;

    test.submit_turn("Deploy the release").await?;
    // Blocked task is allowed to stop without triggering a continuation.
    assert_eq!(turn1_mock.requests().len(), 2);

    // Cold resume into a new Session from the rollout file.
    let resumed = builder.restart(&server, &test).await?;

    let read_js = r#"
const t = await task.get();
text(JSON.stringify({ rev: t.revision, status: t.status, resume_context: t.resume_context, evidence: t.items[0].evidence }));
"#;
    let turn2_mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-r1", "call-read", read_js),
            sse_msg("resp-r2", "msg-r2", "Still blocked."),
        ],
    )
    .await;

    resumed
        .submit_turn("Check task status after resume")
        .await?;
    let reqs = turn2_mock.requests();
    assert_eq!(reqs.len(), 2);
    assert!(
        request_contains_developer_text(&reqs[0], "<native_task_state>"),
        "expected cold resume to inject authoritative <native_task_state> developer item"
    );
    let parsed = parse_last_json_output(&reqs[1], "call-read")?;
    assert_eq!(parsed["rev"], 2);
    assert_eq!(parsed["status"], "blocked");
    assert_eq!(
        parsed["resume_context"],
        "Resume once PROD_TOKEN is provided"
    );
    assert_eq!(parsed["evidence"], "PROD_TOKEN env var unset");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_fork_isolates_parent_and_child_mutations() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let parent = builder.build(&server).await?;

    let seed_js = r#"
await task.start({
  title: "Shared base task",
  note: "Base state",
  items: [{ id: "step1", outcome: "Prepare", source: "user", status: "active" }],
});
await task.update({
  status: "blocked",
  note: "Paused at fork point",
  upsert_items: [{ id: "step1", outcome: "Prepare", source: "user", status: "blocked", evidence: "Waiting" }],
});
text("seeded");
"#;
    mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-p1", "call-seed", seed_js),
            sse_msg("resp-p2", "msg-p2", "Paused."),
        ],
    )
    .await;
    parent.submit_turn("Start and pause").await?;

    let parent_rollout = parent.codex.rollout_path().expect("parent rollout path");
    let NewThread { thread: fork, .. } = parent
        .thread_manager
        .fork_legacy_thread(
            ForkSnapshot::TruncateBeforeNthUserMessage(usize::MAX),
            StartThreadOptions::new(parent.config.clone()),
            parent_rollout,
        )
        .await?;

    // Mutate parent AFTER fork.
    let parent_mutate_js = r#"
await task.update({ note: "Parent mutated after fork" });
text("parent-updated");
"#;
    mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-p3", "call-pm", parent_mutate_js),
            sse_msg("resp-p4", "msg-p4", "Parent updated."),
        ],
    )
    .await;
    parent.submit_turn("Update parent").await?;

    // Fork must see the fork-point state (rev 2, "Paused at fork point"), not parent rev 3,
    // and mutate independently.
    let fork_check_js = r#"
const before = await task.get();
const after = await task.update({ note: "Fork independent update" });
text(JSON.stringify({ beforeRev: before.revision, beforeNote: before.note, afterNote: after.note }));
"#;
    let fork_mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-f1", "call-fork", fork_check_js),
            sse_msg("resp-f2", "msg-f2", "Fork updated."),
        ],
    )
    .await;

    fork.start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
        text: "Check fork isolation".to_string(),
        text_elements: Vec::new(),
    }]))
    .await?;
    let _ = wait_for_event(&fork, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;

    let fork_reqs = fork_mock.requests();
    assert_eq!(fork_reqs.len(), 2);
    assert!(request_contains_developer_text(
        &fork_reqs[0],
        "<native_task_state>"
    ));
    let fork_parsed = parse_last_json_output(&fork_reqs[1], "call-fork")?;
    assert_eq!(fork_parsed["beforeRev"], 2);
    assert_eq!(fork_parsed["beforeNote"], "Paused at fork point");
    assert_eq!(fork_parsed["afterNote"], "Fork independent update");

    // Verify parent still has parent note (fork mutation did not leak back).
    let parent_verify_js = r#"
const t = await task.get();
text(JSON.stringify({ rev: t.revision, note: t.note }));
"#;
    let parent_verify_mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-p5", "call-pv", parent_verify_js),
            sse_msg("resp-p6", "msg-p6", "Parent intact."),
        ],
    )
    .await;
    parent.submit_turn("Verify parent").await?;
    let pv_reqs = parent_verify_mock.requests();
    let pv_parsed = parse_last_json_output(&pv_reqs[1], "call-pv")?;
    assert_eq!(pv_parsed["rev"], 3);
    assert_eq!(pv_parsed["note"], "Parent mutated after fork");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_new_context_preserves_and_reinjects_state() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let test = builder.build(&server).await?;

    let start_js = r#"
await task.start({
  title: "Refactor parser",
  note: "Mid-migration",
  resume_context: "Continue from token stream tests",
  items: [{ id: "parse", outcome: "Update parser", source: "user", status: "active" }],
});
text("started");
"#;
    let read_and_complete_js = r#"
const current = await task.get();
const done = await task.complete({
  note: "Completed after new_context",
  upsert_items: [{ id: "parse", outcome: "Update parser", source: "user", status: "done", evidence: "parser tests green" }],
});
text(JSON.stringify({ seenTitle: current.title, seenResume: current.resume_context, doneStatus: done.status }));
"#;

    let mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-nc-1", "call-nc-start", start_js),
            sse(vec![
                ev_response_created("resp-nc-2"),
                responses::ev_function_call("call-nc-reset", "new_context", "{}"),
                ev_completed("resp-nc-2"),
            ]),
            sse_exec("resp-nc-3", "call-nc-complete", read_and_complete_js),
            sse_msg("resp-nc-4", "msg-nc-4", "Done after new_context."),
        ],
    )
    .await;

    test.submit_turn("Refactor the parser across a new_context window")
        .await?;

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 4);
    assert!(
        request_contains_developer_text(&reqs[2], "<native_task_state>"),
        "expected new_context to inject <native_task_state> into fresh context window"
    );
    assert!(
        request_contains_developer_text(&reqs[2], "Continue from token stream tests"),
        "expected resume_context to survive new_context"
    );

    let parsed = parse_last_json_output(&reqs[3], "call-nc-complete")?;
    assert_eq!(parsed["seenTitle"], "Refactor parser");
    assert_eq!(parsed["seenResume"], "Continue from token stream tests");
    assert_eq!(parsed["doneStatus"], "completed");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_stop_gate_stall_limit_survives_reads_and_noop_updates() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let test = task_test_builder().build(&server).await?;

    let start_js = r#"
const started = await task.start({
  title: "Stall test task",
  note: "Initial note",
  items: [{ id: "1", outcome: "Finish work", source: "user", status: "active" }],
});
text(JSON.stringify({ rev: started.revision }));
"#;
    let read_js = r#"
const current = await task.get();
text(JSON.stringify({ rev: current.revision }));
"#;
    let noop_update_js = r#"
const updated = await task.update({ note: "  Initial note  " });
text(JSON.stringify({ rev: updated.revision }));
"#;

    // 1: start task
    // 2: stop attempt 1 -> continuation 1
    // 3: task.get() (read-only follow-up must not reset stall count)
    // 4: stop attempt 2 -> continuation 2
    // 5: identical no-op task.update() (must not bump revision or reset stall count)
    // 6: stop attempt 3 -> continuation 3
    // 7: stop attempt 4 -> hits MAX_NATIVE_TASK_STOP_STALLED_ATTEMPTS (3) and exits cleanly
    let mock = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-st-1", "call-st-start", start_js),
            sse_msg("resp-st-2", "msg-st-2", "Trying to stop #1"),
            sse_exec("resp-st-3", "call-st-read", read_js),
            sse_msg("resp-st-4", "msg-st-4", "Trying to stop #2"),
            sse_exec("resp-st-5", "call-st-noop", noop_update_js),
            sse_msg("resp-st-6", "msg-st-6", "Trying to stop #3"),
            sse_msg("resp-st-7", "msg-st-7", "Trying to stop #4"),
        ],
    )
    .await;

    test.submit_turn("Work on stall test task").await?;

    let reqs = mock.requests();
    assert_eq!(
        reqs.len(),
        7,
        "expected stall limit to stop after 3 continuations"
    );
    let noop_parsed = parse_last_json_output(&reqs[5], "call-st-noop")?;
    assert_eq!(noop_parsed["rev"], 1, "no-op update should keep revision 1");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_parallel_updates_preserve_both_changes_on_cold_resume() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let test = builder.build(&server).await?;

    let parallel_js = r#"
await task.start({
  title: "Parallel updates",
  note: "Initial",
  items: [
    { id: "a", outcome: "First item", source: "user", status: "active" },
    { id: "b", outcome: "Second item", source: "user", status: "pending" },
  ],
});
await Promise.all([
  task.update({ note: "Updated note from branch 1" }),
  task.update({
    upsert_items: [
      { id: "a", outcome: "First item", source: "user", status: "done", evidence: "branch 2 done" },
      { id: "b", outcome: "Second item", source: "user", status: "active" },
    ],
  }),
]);
const after = await task.get();
text(JSON.stringify({ rev: after.revision, note: after.note, aStatus: after.items[0].status, bStatus: after.items[1].status }));
"#;
    let resume_check_js = r#"
const current = await task.get();
text(JSON.stringify({ rev: current.revision, note: current.note, aStatus: current.items[0].status, bStatus: current.items[1].status }));
"#;

    let mock1 = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-par-1", "call-par-1", parallel_js),
            sse_msg("resp-par-2", "msg-par-2", "Stopping with active item b"),
            sse_exec(
                "resp-par-3",
                "call-par-block",
                r#"await task.update({ status: "blocked", upsert_items: [{ id: "b", outcome: "Second item", source: "user", status: "blocked", evidence: "waiting" }] }); text("ok");"#,
            ),
            sse_msg("resp-par-4", "msg-par-4", "Blocked on item b"),
        ],
    )
    .await;

    test.submit_turn("Run parallel task updates").await?;

    let reqs1 = mock1.requests();
    let parsed1 = parse_last_json_output(&reqs1[1], "call-par-1")?;
    assert_eq!(parsed1["rev"], 3);
    assert_eq!(parsed1["note"], "Updated note from branch 1");
    assert_eq!(parsed1["aStatus"], "done");
    assert_eq!(parsed1["bStatus"], "active");

    // Cold resume and verify both parallel updates survived in order.
    let resumed = builder.restart(&server, &test).await?;
    let mock2 = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-par-res-1", "call-par-res-1", resume_check_js),
            sse_msg("resp-par-res-2", "msg-par-res-2", "Confirmed"),
        ],
    )
    .await;

    resumed
        .submit_turn("Check restored parallel updates")
        .await?;
    let reqs2 = mock2.requests();
    let parsed2 = parse_last_json_output(&reqs2[1], "call-par-res-1")?;
    assert_eq!(parsed2["rev"], 4);
    assert_eq!(parsed2["note"], "Updated note from branch 1");
    assert_eq!(parsed2["aStatus"], "done");
    assert_eq!(parsed2["bStatus"], "blocked");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_task_clear_allows_stop_and_persists_across_cold_resume() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = MockServer::start().await;
    let mut builder = task_test_builder();
    let test = builder.build(&server).await?;

    let start_and_clear_js = r#"
const help = task.help();
if (!help.includes("task.clear")) throw new Error("missing help");
const started = await task.start({
  title: "Abandoned work",
  items: [{ id: "L1", outcome: "Do step 1" }],
});
const cleared = await task.clear({ reason: "User switched priorities" });
const after = await task.get();
text(JSON.stringify({ startedStatus: started.status, cleared, after }));
"#;

    let mock1 = mount_sse_sequence(
        &server,
        vec![
            sse_exec("resp-clr-1", "call-clr-1", start_and_clear_js),
            sse_msg("resp-clr-2", "msg-clr-2", "Task cleared."),
        ],
    )
    .await;

    test.submit_turn("Start then clear task").await?;
    let reqs1 = mock1.requests();
    assert_eq!(
        reqs1.len(),
        2,
        "cleared task must not trigger stop-gate continuation"
    );
    let parsed1 = parse_last_json_output(&reqs1[1], "call-clr-1")?;
    assert_eq!(parsed1["startedStatus"], "pending");
    assert!(parsed1["cleared"].is_null());
    assert!(parsed1["after"].is_null());

    // Cold resume should still observe no active task.
    let resumed = builder.restart(&server, &test).await?;
    let mock2 = mount_sse_sequence(
        &server,
        vec![
            sse_exec(
                "resp-clr-res-1",
                "call-clr-res-1",
                "text(JSON.stringify({ current: await task.get() }));",
            ),
            sse_msg("resp-clr-res-2", "msg-clr-res-2", "Still empty."),
        ],
    )
    .await;

    resumed
        .submit_turn("Check cleared task after resume")
        .await?;
    let reqs2 = mock2.requests();
    assert_eq!(reqs2.len(), 2);
    let parsed2 = parse_last_json_output(&reqs2[1], "call-clr-res-1")?;
    assert!(parsed2["current"].is_null());
    Ok(())
}
