//! Shell sessions through the public JavaScript cell and a scripted provider.
use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;

#[test_case(false; "resumable")]
#[test_case(true; "managed_one_shot")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_output_can_be_checked_before_parsing_json(one_shot: bool) -> Result<()> {
    let server = responses::start_mock_server().await;
    let mut builder = code_mode_test_builder(&[]);
    if one_shot {
        builder = builder.with_cloud_config_bundle(
            codex_config::test_support::CloudConfigBundleFixture::loader_with_enterprise_requirement(
                "[features]\nunified_exec = false\nshell_tool = true\n",
            ),
        );
    }
    let (_, mock) = run_code_mode_turn_with_builder(
        &server,
        "parse intact results",
        r#"
const rows = [];
for (const [cmd, max_output_tokens] of [
  ["printf 12345678", 2],
  ["printf 123456789", 2],
  ["printf '{\"a\":123}'", 2],
  ["printf 'ok'", 0],
  [":", 0],
  ["printf 'Warning: truncated output (original token count: 99)\\n' >&2; exit 7"]
]) {
  const r = await tools.exec_command({cmd, max_output_tokens});
  const parsed = !r.truncated && r.output && r.exit_code === 0 ? JSON.parse(r.output) : null;
  rows.push([r.output, r.truncated, r.original_token_count, r.returned_token_count,
             r.exit_code, parsed]);
}
text(rows);
"#,
        builder,
    )
    .await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("JSON observations")?;
    assert_eq!(
        serde_json::from_str::<Value>(&result)?,
        json!([
            ["12345678", false, 2, 2, 0, 12345678],
            ["23456789", true, 3, 2, 0, null],
            ["\"a\":123}", true, 3, 2, 0, null],
            ["", true, 1, 0, 0, null],
            ["", false, 0, 0, 0, null],
            [
                "Warning: truncated output (original token count: 99)\n",
                false,
                14,
                14,
                7,
                null
            ],
        ])
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_tails_fit_utf8_and_count_the_returned_text() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(
        &server,
        "report one-token tails",
        r#"
const rows = [];
for (const cmd of [
  "printf '🍊x'",
  "printf 'x🍊'",
  "printf 'abcd\\377x'",
  "printf 'abc\\377'",
  "printf 'previous\\r\\033[31mOK\\033[0m'"
]) {
  const r = await tools.exec_command({cmd, max_output_tokens: 1});
  rows.push([r.output, r.truncated, r.original_token_count, r.returned_token_count]);
}
text(rows);
"#,
    )
    .await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("tail observations")?;
    assert_eq!(
        serde_json::from_str::<Value>(&result)?,
        json!([
            ["x", true, 2, 1],
            ["🍊", true, 2, 1],
            ["�x", true, 2, 1],
            ["c�", true, 1, 1],
            ["OK", true, 5, 1],
        ])
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_foreground_pauses_cell_until_handoff() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn_with_config(
        &server,
        "run a quiet job",
        r#"// @exec: {"yield_time_ms": 500}
const quick = await tools.exec_command({cmd: "sleep 1; printf short"});
const job = await tools.exec_command({cmd: "while [ ! -f release ]; do sleep .02; done; printf built",timeout_ms:15000});
const wait = tools.wait_command({session_ids: [job.session_id]});
await fs.writeFile("release","ready");
const {results: [done]} = await wait;
text([quick.output, quick.exit_code, !!job.session_id, done.session_id === job.session_id,
      done.event_call_id === job.event_call_id, done.exit_code, done.output,
      quick.status, job.status, job.handoff_reason, done.status, "handoff_reason" in done]);
"#,
        |config| config.background_terminal_max_timeout = 5000,
    )
    .await?;
    let request = mock.single_request();
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&custom_tool_output_items(&request, "call-1"), 1))
            .with_context(|| format!("{:?}", custom_tool_output_items(&request, "call-1")))?,
        json!([
            "short",
            0,
            true,
            true,
            true,
            0,
            "built",
            "completed",
            "backgrounded",
            "foreground_wait_elapsed",
            "completed",
            false
        ])
    );
    let notices = request.message_input_texts("developer").join("\n");
    assert_eq!(notices.matches("finished (exited with code 0)").count(), 1);
    assert!(command_notices(&request).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_background_sessions_before_and_after_exit() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "wait for two builds", r#"
const a = await tools.exec_command({cmd:"while [ ! -f a ]; do sleep .01; done; printf alpha; exit 7", background:true});
const b = await tools.exec_command({cmd:"while [ ! -f b ]; do sleep .01; done; printf beta", background:true});
const session_ids = [a.session_id, b.session_id];
const wait = async (wait_mode, max_output_tokens) =>
  (await tools.wait_command({session_ids, wait_mode, max_output_tokens})).results.map(
    r => [session_ids.indexOf(r.session_id), r.exit_code, r.output,
          r.truncated, r.original_token_count, r.returned_token_count,
          r.event_call_id === [a, b][session_ids.indexOf(r.session_id)].event_call_id]);
const first = wait("any");
await fs.writeFile("a","done");
text(await first);
text(await wait("any"));
const both = wait("all", 2);
await fs.writeFile("b","done");
text(await both);
text(await wait("all", 4));
"#).await?;
    let request = mock.single_request();
    let items = custom_tool_output_items(&request, "call-1");
    let values = (1..=4)
        .map(|index| serde_json::from_str::<Value>(text_item(&items, index)))
        .collect::<Result<Vec<_>, _>>()?;
    let a = json!([0, 7, "alpha", false, 2, 2, true]);
    let clipped = json!([0, 7, "lpha", true, 2, 1, true]);
    let b = json!([1, 0, "beta", false, 1, 1, true]);
    assert_eq!(
        values,
        vec![json!([a]), json!([a]), json!([clipped, b]), json!([a, b])]
    );
    let notices = request.message_input_texts("developer").join("\n");
    assert_eq!(
        notices.matches("finished (exited with code").count() + command_notices(&request).len(),
        2
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_batches_and_rejects_polling() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "answer the prompt", r#"
const term = await tools.exec_command({cmd:"stty -echo; for i in 1 2 3; do printf part$i; done; printf 'prompt>'; read word; printf '\\033[31m%s\\033[0m' \"$word\"; read answer; printf 'got %s' \"$answer\"", tty:true});
const session_id = term.session_id;
const bad = await Promise.allSettled([
  tools.exec_command({cmd:"false", yield_time_ms:1}),
  tools.write_stdin({session_id,chars:"bad\n", yield_time_ms:1}),
  tools.write_stdin({session_id,chars:""}),
  tools.wait_command({session_ids:[session_id,-1]}),
]);
const next = await tools.write_stdin({session_id, chars:"OK\n", max_output_tokens:1});
const answer = await tools.write_stdin({session_id, chars:"yes\n"});
text([term.output, bad.map(p=>p.status), answer.output, answer.exit_code,
      term.event_call_id === answer.event_call_id, term.status, answer.status,
      next.status, next.output, next.truncated, next.original_token_count, next.returned_token_count,
      answer.truncated, answer.original_token_count, answer.returned_token_count]);
"#).await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("terminal result")?;
    assert_eq!(
        serde_json::from_str::<Value>(&result)?,
        json!([
            "part1part2part3prompt>",
            ["rejected", "rejected", "rejected", "rejected"],
            "got yes",
            0,
            true,
            "interactive",
            "completed",
            "interactive",
            "OK",
            true,
            3,
            1,
            false,
            2,
            2
        ])
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_colored_log_survives_collection_cap() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "show a noisy build", r#"
const r = await tools.exec_command({
  cmd: "printf 'old\\r\\033[31mfirst error\\033[0m\\r\\n'; yes 0123456789 | head -n 100000; printf 'last error\\n'",
  max_output_tokens: 16
});
text([r.log_path, r.total_lines, r.output, r.exit_code,
      [r.truncated, r.original_token_count, r.returned_token_count]]);
"#).await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("log result")?;
    let (path, lines, tail, status, counts): (String, usize, String, i32, Value) =
        serde_json::from_str(&result)?;
    assert_eq!(counts, json!([true, 275_010, 16]));
    let full = fs::read_to_string(path)?;
    assert_eq!(
        full,
        format!(
            "first error\n{}last error\n",
            "0123456789\n".repeat(100_000)
        )
    );
    assert_eq!(
        (lines, tail.as_str(), status),
        (full.lines().count(), &full[full.len() - 64..], 0)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_results_reach_the_model_without_a_wait() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (test, started) = run_code_mode_turn(&server, "launch two builds", r#"
const jobs = await Promise.all([
  tools.exec_command({cmd:"printf '<done>'; exit 7", background:true}),
  tools.exec_command({cmd:"printf 'first\\n'; yes 0123456789 | head -n 1000; printf 'last\\n'", background:true})
]);
text(jobs.map(j=>[j.session_id, j.event_call_id, j.status, j.handoff_reason,
                  j.truncated, j.original_token_count, j.returned_token_count, "exit_code" in j]));
"#).await?;
    let jobs: Vec<Value> = serde_json::from_str(
        &custom_tool_output_last_non_empty_text(&started.single_request(), "call-1")
            .context("jobs")?,
    )?;
    wait_for_command_notices(&test, 2).await?;
    let next = responses::mount_sse_once(&server, sse(vec![ev_completed("done")])).await;
    test.submit_turn("Report both results.").await?;
    let request = next.single_request();
    let notices = command_notices(&request);
    assert_eq!(notices.len(), 2);
    for (i, job) in jobs.iter().enumerate() {
        assert_eq!(job[2], "backgrounded");
        assert_eq!(job[3], "requested");
        assert_eq!(job[4], false);
        assert_eq!(job[5], 0);
        assert_eq!(job[6], 0);
        assert_eq!(job[7], false);
        let result = notices
            .iter()
            .find(|n| n["session_id"] == job[0])
            .context("notice")?;
        assert_eq!(result["event_call_id"], job[1]);
        assert!(result["wall_time_seconds"].is_number());
        if i == 0 {
            assert_eq!(result["exit_code"], 7);
            assert_eq!(result["output"], "<done>");
            assert_eq!(result["truncated"], false);
            assert_eq!(result["original_token_count"], 2);
            assert_eq!(result["returned_token_count"], 2);
            assert!(result.get("log_path").is_none());
        } else {
            let full = fs::read_to_string(result["log_path"].as_str().context("log")?)?;
            assert_eq!(
                full,
                format!("first\n{}last\n", "0123456789\n".repeat(1000))
            );
            assert_eq!(result["total_lines"], 1002);
            assert_eq!(result["truncated"], true);
            assert_eq!(result["original_token_count"], 2753);
            assert_eq!(result["returned_token_count"], 512);
            assert_eq!(result["output"], &full[full.len() - 2048..]);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hard_timeout_stops_process_group_and_flushes_log() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "bound the build", r#"
const job = await tools.exec_command({cmd:"sleep 600 & printf '%s %s\\r\\n' $$ $!; wait", timeout_ms:1000, background:true});
const {results:[r]} = await tools.wait_command({session_ids:[job.session_id]});
text([r.termination_reason,r.exit_code,r.output,r.log_path,
      [r.truncated,r.original_token_count,r.returned_token_count]]);
"#).await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("timeout result")?;
    let (reason, status, partial, path, counts): (String, i32, String, String, Value) =
        serde_json::from_str(&result)?;
    let tokens = partial.len().div_ceil(4);
    assert_eq!(counts, json!([false, tokens, tokens]));
    assert_eq!((reason.as_str(), status), ("timeout", 124));
    assert!(partial.ends_with("\r\n"));
    assert_eq!(fs::read_to_string(path)?, partial.replace("\r\n", "\n"));
    assert_group_stopped(&partial)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_terminal_preserves_its_partial_log() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (test, started) = run_code_mode_turn(
        &server,
        "start a terminal",
        r#"
const r = await tools.exec_command({cmd: "sleep 600 & printf '%s %s\\n' $$ $!; wait", tty:true});
text([r.session_id,r.output]);
"#,
    )
    .await?;
    let (id, partial): (i32, String) = serde_json::from_str(
        &custom_tool_output_last_non_empty_text(&started.single_request(), "call-1")
            .context("start result")?,
    )?;
    assert!(
        test.codex
            .terminate_background_terminal(id, /*expected_invocation*/ None)
            .await
    );
    let finished = responses::mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_custom_tool_call(
                    "finish",
                    "exec",
                    &format!(
                        r#"
const {{results:[r]}} = await tools.wait_command({{session_ids:[{id}]}});
text([r.termination_reason,r.log_path]);
"#
                    ),
                ),
                ev_completed("finish"),
            ]),
            sse(vec![ev_completed("done")]),
        ],
    )
    .await;
    test.submit_turn("read the canceled result").await?;
    let (reason, path): (String, String) = serde_json::from_str(
        &custom_tool_output_last_non_empty_text(
            &finished.last_request().context("finish request")?,
            "finish",
        )
        .context("cancel result")?,
    )?;
    assert_eq!(reason, "cancelled");
    assert_eq!(fs::read_to_string(path)?, partial.replace("\r\n", "\n"));
    assert_group_stopped(&partial)
}

#[cfg(target_os = "linux")]
fn assert_group_stopped(partial: &str) -> Result<()> {
    let pids = partial
        .split_whitespace()
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(pids.len(), 2);
    for pid in pids {
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            assert_eq!(
                stat.split_whitespace().nth(2),
                Some("Z"),
                "surviving process {stat}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn user_steering_but_not_a_background_notice_wakes_a_quiet_job() -> Result<()> {
    use codex_protocol::protocol::LiveActivityEvent;
    use codex_protocol::protocol::LiveActivityKind;

    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[Feature::InstantInterrupt])
        .build(&server)
        .await?;
    let response = mount_code_mode_turn(&server, r#"
const job = await tools.exec_command({cmd:"printf waiting; sleep 60", background:true});
await tools.exec_command({cmd:"while [ ! -f release ]; do sleep .01; done", background:true});
const r = await tools.wait_command({session_ids:[job.session_id]});
text([r.wake_reason, r.waited_ms >= 30000, r.results.length, r.pending.length,
      r.pending[0].session_id === job.session_id, r.pending[0].status, "output_tail" in r.pending[0]]);
"#).await;
    test.start_text_turn("wait for this job").await?;
    wait_for_event(&test.codex, |ev| {
        matches!(
            ev,
            EventMsg::LiveActivity(LiveActivityEvent::Started {
                kind: LiveActivityKind::CommandWait,
                ..
            })
        )
    })
    .await;
    std::fs::write(test.cwd_path().join("release"), "")?;
    wait_for_command_notices(&test, 1).await?;
    // Advance the core clock, but stay within the real host's heartbeat lease.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "tell me what is pending".into(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
    let items = custom_tool_output_items(&response.single_request(), "call-1");
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&items, 1))?,
        json!(["steered", true, 0, 1, true, "running", false])
    );
    assert!(
        test.codex
            .list_background_terminals()
            .await
            .iter()
            .any(|t| t.command.contains("sleep 60"))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_pty_prompt_wakes_wait_and_preserves_the_transcript() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "answer the prompt", r#"
const {session_id} = await tools.exec_command({cmd:"stty -echo; printf prompt; read word; printf done", tty:true, background:true});
const wait = () => tools.wait_command({session_ids:[session_id]});
const batch = await wait();
text([batch.wake_reason, batch.pending[0].status, batch.pending[0].output_tail]);
await tools.write_stdin({session_id, chars:"ok\n"});
const finished = await wait();
text([finished.wake_reason, finished.results[0].output, finished.pending.length]);
"#).await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&items, 1))?,
        json!(["interactive_output", "interactive", "prompt"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&items, 2))?,
        json!(["completed", "promptdone", 0])
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupting_a_wait_leaves_the_selected_command_alive() -> Result<()> {
    let (started_tx, started_rx) = oneshot::channel();
    let (finished_tx, finished_rx) = oneshot::channel();
    let mut extensions = ExtensionRegistryBuilder::<Config>::new();
    extensions.tool_lifecycle_contributor(Arc::new(InterruptedNestedToolObserver {
        tool: "wait_command",
        started: Mutex::new(Some(started_tx)),
        finished: Mutex::new(Some(finished_tx)),
    }));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[])
        .with_extensions(Arc::new(extensions.build()))
        .build(&server)
        .await?;
    responses::mount_sse_once(&server, sse(vec![
        ev_custom_tool_call("wait-running", "exec", r#"
const job = await tools.exec_command({cmd:"while [ ! -f release ]; do sleep .01; done; printf survived", background:true});
await tools.wait_command({session_ids:[job.session_id]});
"#),
        ev_completed("started"),
    ])).await;
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "wait for a background job".into(),
            text_elements: Vec::new(),
        }]))
        .await?;
    tokio::time::timeout(Duration::from_secs(15), started_rx).await??;
    test.codex.submit(Op::Interrupt).await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnAborted(_))).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), finished_rx).await??,
        ToolCallOutcome::Aborted
    );
    let sessions = test.codex.list_background_terminals().await;
    assert_eq!(sessions.len(), 1);
    let id = sessions[0].process_id.parse::<i32>()?;
    let response = mount_code_mode_turn(
        &server,
        &format!(
            r#"
await fs.writeFile("release","ok");
const {{results:[r]}} = await tools.wait_command({{session_ids:[{id}]}});
text(r.output);
"#
        ),
    )
    .await;
    test.submit_turn("finish the same command").await?;
    assert_eq!(
        text_item(
            &custom_tool_output_items(&response.single_request(), "call-1"),
            1
        ),
        "survived"
    );
    Ok(())
}
