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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cd_shell_evidence_pins_workdir_and_plain_directory_for_undo() -> Result<()> {
    use codex_change_history::{ChangeHistoryStore, MutationDirection, compose_diff};

    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let base = test.cwd_path().canonicalize()?;
    let nested = base.join("repo/src");
    let plain = base.join("plain");
    fs::create_dir_all(&nested)?;
    fs::create_dir(&plain)?;
    fixture_git(&base, &["init", "repo"])?;
    fs::write(base.join("repo/.gitignore"), "/src/secret\n")?;
    fs::write(plain.join("edit"), "old\n")?;
    fs::write(plain.join("remove"), "gone\n")?;
    fs::write(plain.join(".ignore"), "ignored\n")?;

    let _mock = responses::mount_sse_sequence(&server, vec![
        cell("explicit", r#"
await tools.exec_command({workdir:"repo", cmd:"echo checkout > file"});
await tools.exec_command({workdir:"repo/src", cmd:"echo local > file; echo hidden > secret; echo sibling > ../outside"});
cd("plain");
"#),
        cell("plain", r#"
await tools.exec_command({cmd:"echo new > edit; echo added > create; rm remove; echo hidden > ignored"});
cd("..");
"#),
        sse(vec![ev_completed("done")]),
    ]).await;
    test.submit_turn("Edit in a subdirectory and a plain directory.")
        .await?;
    assert_eq!(fs::read(base.join("repo/outside"))?, b"sibling\n");
    assert!(!plain.join(".git").exists());
    let store =
        ChangeHistoryStore::open_existing(codex_protocol::shell_environment::change_history_path(
            test.codex_home_path(),
            test.session_configured.session_id,
        ))?;
    let ids = store
        .list_entries()?
        .into_iter()
        .map(|e| e.id)
        .collect::<Vec<_>>();
    let records = store.load_records(&ids)?;
    assert_eq!(records.len(), 3, "{records:?}");
    assert_eq!(records[1].metadata.workspace_root, base.join("repo"));
    assert!(records[1].shell_roots.contains_key(&nested));
    assert_eq!(records[2].metadata.workspace_root, plain);
    let diffs = compose_diff(&store, &records, &[])?;
    let paths = diffs
        .iter()
        .map(|d| d.stats.rel_path.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        paths,
        ["file", "src/file", "create", "edit", "remove"]
            .into_iter()
            .collect()
    );
    assert!(diffs.iter().any(|d| d.unified_diff.contains("-old\n+new")));
    let filter = ["file".to_owned()];
    store.mutate_workspace(MutationDirection::Revert, &ids, &filter, "agent", "session")?;
    assert!(!base.join("repo/file").exists());
    assert_eq!(fs::read(nested.join("file"))?, b"local\n");
    store.mutate_workspace(MutationDirection::Apply, &ids, &filter, "agent", "session")?;

    let mutate = |direction| store.mutate_workspace(direction, &ids, &[], "agent", "session");
    mutate(MutationDirection::Revert)?;
    assert!(!nested.join("file").exists());
    assert_eq!(fs::read(nested.join("secret"))?, b"hidden\n");
    assert_eq!(fs::read(base.join("repo/outside"))?, b"sibling\n");
    assert_eq!(fs::read(plain.join("edit"))?, b"old\n");
    assert_eq!(fs::read(plain.join("remove"))?, b"gone\n");
    assert!(!plain.join("create").exists());
    assert_eq!(fs::read(plain.join("ignored"))?, b"hidden\n");
    let reapplied = mutate(MutationDirection::Apply)?.recorded.unwrap();
    assert_eq!(fs::read(nested.join("file"))?, b"local\n");
    assert_eq!(fs::read(plain.join("edit"))?, b"new\n");
    assert_eq!(fs::read(plain.join("create"))?, b"added\n");
    assert!(!plain.join("remove").exists());

    fs::rename(&plain, base.join("original"))?;
    fs::create_dir(&plain)?;
    fs::write(plain.join("edit"), "new\n")?;
    fs::write(plain.join("create"), "added\n")?;
    for selection in [&ids[..], std::slice::from_ref(&reapplied.id)] {
        let err = store
            .mutate_workspace(
                MutationDirection::Revert,
                selection,
                &[],
                "agent",
                "session",
            )
            .unwrap_err();
        assert!(err.to_string().contains("replaced"), "{err}");
    }
    assert_eq!(fs::read(plain.join("edit"))?, b"new\n");
    assert_eq!(fs::read(nested.join("file"))?, b"local\n");
    Ok(())
}

fn fixture_git(cwd: &Path, args: &[&str]) -> Result<()> {
    let output = std::process::Command::new("git")
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()?;
    anyhow::ensure!(output.status.success(), "{output:?}");
    Ok(())
}

fn record_cwd_hooks(home: &Path) {
    let script = home.join("record.py");
    fs::write(&script, r#"import json, pathlib, sys
event = json.load(sys.stdin)
with pathlib.Path(__file__).with_name("events").open("a") as log:
    print(json.dumps([event["hook_event_name"],event.get("tool_name"),event["cwd"],str(pathlib.Path.cwd())]),file=log)
"#).unwrap();
    let command = json!([{"type":"command","command":format!("python3 \"{}\"", script.display())}]);
    let group = json!([{"hooks":command}]);
    fs::write(
        home.join("hooks.json"),
        json!({"hooks":{
            "PostToolUse":[{"matcher":"^(Bash|mcp__rmcp__echo)$","hooks":command}],
            "UserPromptSubmit":group,"Stop":group,"Interrupt":group,"CwdChanged":group
        }})
        .to_string(),
    )
    .unwrap();
}

fn cwd_events(test: &TestCodex) -> Result<Vec<Value>> {
    Ok(fs::read_to_string(test.codex_home_path().join("events"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<_>>()?)
}

fn cell(id: &str, code: &str) -> String {
    sse(vec![
        ev_response_created(id),
        ev_custom_tool_call(id, "exec", code),
        ev_completed(id),
    ])
}

#[test_case(true; "same_cell")]
#[test_case(false; "committed_switch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cd_worktree_cleanup_keeps_hooks_live(same_cell: bool) -> Result<()> {
    let server = responses::start_mock_server().await;
    let bin = stdio_server_bin()?;
    let test = code_mode_test_builder(&[])
        .with_pre_build_hook(record_cwd_hooks)
        .with_config(move |config| {
            core_test_support::hooks::trust_discovered_hooks(config);
            let mcp = serde_json::from_value(json!({"command":bin, "cwd":config.cwd})).unwrap();
            config
                .mcp_servers
                .set(HashMap::from([("rmcp".to_string(), mcp)]))
                .unwrap();
            config.notify = Some(vec![
                "python3".into(),
                "-c".into(),
                r#"import json,pathlib,sys
data=json.loads(sys.argv[2])
if data["last-assistant-message"]=="cleaned":
    path=pathlib.Path(sys.argv[1])
    tmp=path.with_suffix(".tmp")
    tmp.write_text(data["cwd"])
    tmp.replace(path)"#
                    .into(),
                config.codex_home.join("notified").display().to_string(),
            ]);
        })
        .build(&server)
        .await?;
    wait_for_mcp_server(&test.codex, "rmcp").await?;
    let root = test.cwd_path().canonicalize()?;
    let task = root.join(".worktrees/task");
    fixture_git(&root, &["init"])?;
    fixture_git(&root, &["commit", "--allow-empty", "-m", "initial"])?;
    fixture_git(&root, &["worktree", "add", "--detach", ".worktrees/task"])?;
    let mut steps = vec![
        cell("enter", "cd('.worktrees/task')"),
        sse(vec![
            ev_assistant_message("ready", "ready"),
            ev_completed("entered"),
        ]),
        cell("fail", "cd('../..'); throw Error('not committed')"),
    ];
    if !same_cell {
        steps.push(cell("leave", "cd('../..')"));
    }
    let cleanup = format!(
        r#"
{}
const result = await tools.exec_command({{workdir:{}, cmd:"GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git worktree remove .worktrees/task"}});
if(result.exit_code !== 0) throw Error(result.output);
await tools.mcp__rmcp__echo({{message:"one"}});
await tools.mcp__rmcp__echo({{message:"two"}});
"#,
        if same_cell { "cd('../..');" } else { "" },
        json!(root)
    );
    steps.push(cell("cleanup", &cleanup));
    steps.push(sse(vec![
        ev_assistant_message("finish", "cleaned"),
        ev_completed("done"),
    ]));
    let mock = responses::mount_sse_sequence(&server, steps).await;
    test.submit_turn("Enter the task checkout.").await?;
    test.submit_text_turn("Return to main and clean up.")
        .await?;
    let events = cwd_events(&test)?;
    assert!(!task.exists(), "{events:?}");
    let fallback = if same_cell {
        root.join(".worktrees")
    } else {
        root.clone()
    };
    let mut expected = vec![
        json!(["UserPromptSubmit", null, root, root]),
        json!(["CwdChanged", null, task, task]),
        json!(["Stop", null, task, task]),
        json!(["UserPromptSubmit", null, task, task]),
    ];
    let changed = json!(["CwdChanged", null, root, root]);
    if !same_cell {
        expected.push(changed.clone());
    }
    expected.push(json!(["PostToolUse", "Bash", root, root]));
    for _ in 0..2 {
        expected.push(json!([
            "PostToolUse",
            "mcp__rmcp__echo",
            fallback,
            fallback
        ]));
    }
    if same_cell {
        expected.push(changed);
    }
    expected.push(json!(["Stop", null, root, root]));
    assert_eq!(
        events,
        expected,
        "{:?}",
        custom_tool_output_items(mock.requests().last().unwrap(), "cleanup")
    );
    let notify = test.codex_home_path().join("notified");
    core_test_support::fs_wait::wait_for_path_exists(&notify, Duration::from_secs(5)).await?;
    assert_eq!(fs::read_to_string(notify)?, root.display().to_string());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cd_steered_input_and_interrupt_observe_committed_cwd() -> Result<()> {
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[Feature::InstantInterrupt])
        .with_pre_build_hook(record_cwd_hooks)
        .with_config(core_test_support::hooks::trust_discovered_hooks)
        .build(&server)
        .await?;
    let root = test.cwd_path().canonicalize()?;
    let next = root.join("next");
    fs::create_dir(&next)?;
    let _mock = responses::mount_sse_sequence(
        &server,
        vec![
            cell("enter", "cd('next')"),
            cell(
                "wait",
                r#"await tools.exec_command({cmd:"while [ ! -f release ]; do sleep .01; done"})"#,
            ),
            cell("interrupt", r#"await tools.exec_command({cmd:"sleep 60"})"#),
        ],
    )
    .await;
    test.start_text_turn("Move and wait.").await?;
    wait_for_event(&test.codex, |ev| {
        matches!(ev, EventMsg::ExecCommandBegin(_))
    })
    .await;
    test.start_text_turn("Continue.").await?;
    fs::write(next.join("release"), "")?;
    wait_for_event(&test.codex, |ev| {
        matches!(ev, EventMsg::ExecCommandBegin(_))
    })
    .await;
    test.codex.submit(Op::Interrupt).await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnAborted(_))).await;
    let mut events = cwd_events(&test)?;
    events.retain(|event| event[0] == "UserPromptSubmit" || event[0] == "Interrupt");
    assert_eq!(
        events,
        vec![
            json!(["UserPromptSubmit", null, root, root]),
            json!(["UserPromptSubmit", null, next, next]),
            json!(["Interrupt", null, next, next]),
        ]
    );
    Ok(())
}
