//! Shell sessions through the public JavaScript cell and a scripted provider.
use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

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
const wait = async wait_mode => (await tools.wait_command({session_ids, wait_mode})).results.map(
  r => [session_ids.indexOf(r.session_id), r.exit_code, r.output]);
const first = wait("any");
await fs.writeFile("a","done");
text(await first);
text(await wait("any"));
const both = wait("all");
await fs.writeFile("b","done");
text(await both);
text(await wait("all"));
"#).await?;
    let request = mock.single_request();
    let items = custom_tool_output_items(&request, "call-1");
    let values = (1..=4)
        .map(|index| serde_json::from_str::<Value>(text_item(&items, index)))
        .collect::<Result<Vec<_>, _>>()?;
    let a = json!([[0, 7, "alpha"]]);
    let both = json!([[0, 7, "alpha"], [1, 0, "beta"]]);
    assert_eq!(values, vec![a.clone(), a, both.clone(), both]);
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
const term = await tools.exec_command({cmd:"stty -echo; for i in 1 2 3; do printf part$i; done; printf 'prompt>'; read answer; printf 'got %s' \"$answer\"", tty:true});
const session_id = term.session_id;
const bad = await Promise.allSettled([
  tools.exec_command({cmd:"false", yield_time_ms:1}),
  tools.write_stdin({session_id,chars:"bad\n", yield_time_ms:1}),
  tools.write_stdin({session_id,chars:""}),
  tools.wait_command({session_ids:[session_id,-1]}),
]);
const answer = await tools.write_stdin({session_id, chars:"yes\n"});
text([term.output, bad.map(p=>p.status), answer.output, answer.exit_code,
      term.event_call_id === answer.event_call_id, term.status, answer.status]);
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
            "completed"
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
text([r.log_path, r.total_lines, r.output, r.exit_code]);
"#).await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("log result")?;
    let (path, lines, tail, status): (String, usize, String, i32) = serde_json::from_str(&result)?;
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
text(jobs.map(j=>[j.session_id, j.event_call_id, j.status, j.handoff_reason]));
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
        let result = notices
            .iter()
            .find(|n| n["session_id"] == job[0])
            .context("notice")?;
        assert_eq!(result["event_call_id"], job[1]);
        assert!(result["wall_time_seconds"].is_number());
        if i == 0 {
            assert_eq!(result["exit_code"], 7);
            assert_eq!(result["output"], "<done>");
            assert!(result.get("log_path").is_none());
        } else {
            let full = fs::read_to_string(result["log_path"].as_str().context("log")?)?;
            assert_eq!(
                full,
                format!("first\n{}last\n", "0123456789\n".repeat(1000))
            );
            assert_eq!(result["total_lines"], 1002);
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
const job = await tools.exec_command({cmd:"sleep 600 & printf '%s %s\\n' $$ $!; wait", timeout_ms:1000, background:true});
const {results:[r]} = await tools.wait_command({session_ids:[job.session_id]});
text([r.termination_reason,r.exit_code,r.output,r.log_path]);
"#).await?;
    let result = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("timeout result")?;
    let (reason, status, partial, path): (String, i32, String, String) =
        serde_json::from_str(&result)?;
    assert_eq!((reason.as_str(), status), ("timeout", 124));
    assert_eq!(fs::read_to_string(path)?, partial);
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
