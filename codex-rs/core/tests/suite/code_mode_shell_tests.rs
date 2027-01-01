//! Shell sessions through the public JavaScript cell and a scripted provider.
use super::*;
use codex_core::code_mode_mcp_contract::native_shell_tool_specs;
use codex_history::InitialHistory;
use codex_history::ResumedHistory;
use codex_protocol::mcp::ClientMcpExtensions;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_thread_store::LoadThreadHistoryParams;
use core_test_support::validate_tool_schema;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_shell_catalog_validates_real_cell_results() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(
        &server,
        "check shell contracts",
        r#"
const foreground = {cmd: "printf 'first'; exit 7", max_output_tokens: 1};
const background = {cmd: "printf 'second'", background: true};
const first = await tools.exec_command(foreground);
const job = await tools.exec_command(background);
const wait = {};
const done = await tools.wait_for(wait);
text([[foreground,first],[background,job],[wait,done]]);
"#,
    )
    .await?;
    let text = custom_tool_output_last_non_empty_text(&mock.single_request(), "call-1")
        .context("shell results")?;
    let calls: [(Value, Value); 3] = serde_json::from_str(&text)?;
    let [exec, wait] = native_shell_tool_specs();
    for ((args, result), spec) in calls.iter().zip([&exec, &exec, &wait]) {
        let codex_tools::ToolSpec::Function(tool) = spec else {
            panic!("expected a function")
        };
        validate_tool_schema(&json!(tool.parameters), args)?;
        validate_tool_schema(&tool.output_schema.as_ref().unwrap().to_value(), result)?;
    }
    assert_eq!(calls[0].1["exit_code"], 7);
    assert_eq!(calls[0].1["truncated"], true);
    assert_eq!(calls[1].1["handoff_reason"], "requested");
    assert_eq!(calls[2].1["results"][0]["output"], "second");
    Ok(())
}

#[test_case(&[]; "server")]
#[test_case(&[Feature::CodeModeHostOutputTruncation]; "client")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_excerpts_keep_original_lines_and_only_selected_bytes(
    disabled: &'static [Feature],
) -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn_with_builder(
        &server,
        "select reviewed lines",
        r#"
const r = await tools.exec_command({cmd: "printf 'omit\\nmatch\\n🍊\\nhidden\\n'"});
text.lines(r.output, 2, 3);
const tail = await tools.exec_command({cmd: "printf 'skip\\nred\\nblue\\n'", max_output_tokens: 2});
text.lines(tail.output, 2, undefined);
for (const args of [[r.output,0], [r.output,5], [r.output,3,1],
                    ["match",1], [r.output.slice(1),1], [tail.output,1,3]]) {
  try { text.lines(...args); throw Error("not rejected"); }
  catch (e) { if (!String(e).startsWith("text.lines(")) throw e; }
}
"#,
        code_mode_test_builder(disabled),
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(!text_item(&items, 0).contains("Runs:"));
    assert_eq!(text_item(&items, 1), "[r1] exit 0 L2-L3\nmatch\n🍊\n");
    assert_eq!(text_item(&items, 2), "[r2:2] exit 0 tail L3\nblue\n");
    Ok(())
}

#[test_case(&[]; "server")]
#[test_case(&[Feature::CodeModeHostOutputTruncation]; "client")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_truncation_keeps_the_right_labels_on_both_ends(
    disabled: &'static [Feature],
) -> Result<()> {
    let server = responses::start_mock_server().await;
    let (test, mock) = run_code_mode_turn_with_builder(
        &server,
        "clip the middle",
        r#"// @exec: {"max_output_tokens": 4}
const a = await tools.exec_command({cmd: "printf aaaaaaaaaaaaaaaa; exit 1"});
const b = await tools.exec_command({cmd: "printf bbbbbbbbbbbbbbbb; exit 2"});
const c = await tools.exec_command({cmd: "printf cccccccccccccccc; exit 3"});
text(c.output);
text("derived");
text(b.output);
text.lines(a.output, 1);
"#,
        code_mode_test_builder(disabled),
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert!(
        text_item(&items, 0).contains("Runs: [r2:2] exit 2\n"),
        "{items:?}"
    );
    let front = text_item(&items, 1);
    assert!(front.starts_with("[r3:3] exit 3\nWarning:"), "{items:?}");
    let spill = assert_regex_match(
        r"cccccccc…\d+ tokens truncated \(id: ([0-9a-f]{8})\)…",
        front,
    );
    let dir = codex_utils_output_truncation::truncated_output_dir(
        &codex_protocol::shell_environment::session_tmp_path(test.session_configured.session_id),
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(&spill[1]))?,
        "cccccccc\nderived\nbbbbbbbbbbbbbbbb\naaaaaaaa"
    );
    assert_eq!(text_item(&items, 2), "[r1] exit 1 L?\naaaaaaaa");
    assert_eq!(items.len(), 3);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_receipt_cannot_be_suppressed_by_a_literal_or_error() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(
        &server,
        "hide output and fail the cell",
        r#"
await tools.exec_command({cmd:"printf withheld"});
text("[r1] exit 0\ninvented");
throw Error("script failed");
"#,
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert!(
        text_item(&items, 0).contains("Script failed\nRuns: [r1] exit 0\n"),
        "{items:?}"
    );
    assert_eq!(text_item(&items, 1), "[r1] exit 0\ninvented");
    assert!(!json!(items).to_string().contains("withheld"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_keeps_plain_lines_and_does_not_publish_filtered_bytes() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(
        &server,
        "report the failure",
        r#"
const r = await tools.exec_command({cmd: "printf 'Running tests\\nFAIL: expected \"ok\"\\n'; exit 1"});
text([r.exit_code, r.output]);
const hidden = await tools.exec_command({cmd: "printf suppressed"});
text(hidden.output.length);
await tools.exec_command({cmd: "printf unprinted"});
"#,
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert_eq!(
        text_item(&items, 1),
        "[r1] exit 1\nRunning tests\nFAIL: expected \"ok\"\n"
    );
    assert_eq!(text_item(&items, 2), "10");
    let header = text_item(&items, 0);
    assert!(
        header.contains("[r2") && header.contains("[r3"),
        "{items:?}"
    );
    let printed = json!(items).to_string();
    assert_eq!(printed.matches("[r1]").count(), 1);
    assert!(!printed.contains("suppressed") && !printed.contains("unprinted"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_uses_launch_slots_not_print_order_or_equal_text() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(
        &server,
        "compare the commands",
        r#"
await fs.writeFile("interleaved", "ignored");
const [a, b] = await Promise.all([
  tools.exec_command({cmd: "printf same; exit 7"}),
  tools.exec_command({cmd: "printf same; exit 8"})
]);
text(b.output);
text("same");
text([a.exit_code, a.output]);
text([7, "same"]);
"#,
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    let b = text_item(&items, 1);
    let a = text_item(&items, 3);
    assert!(b.ends_with(":2] exit 8\nsame"), "{items:?}");
    assert!(
        a.ends_with("] exit 7\nsame") && !a.contains(':'),
        "{items:?}"
    );
    assert_ne!(b.split([':', ']']).next(), a.split([':', ']']).next());
    assert_eq!(text_item(&items, 2), "same");
    assert_eq!(text_item(&items, 4), r#"[7,"same"]"#);
    Ok(())
}

#[test_case(ThreadHistoryMode::Legacy, false; "legacy")]
#[test_case(ThreadHistoryMode::Paginated, false; "paginated")]
#[test_case(ThreadHistoryMode::Paginated, true; "from_reset_checkpoint")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_links_expand_for_commentary_and_after_resume(
    mode: ThreadHistoryMode,
    reset: bool,
) -> Result<()> {
    let server = responses::start_mock_server().await;
    let mut initial = code_mode_test_builder(&[])
        .with_history_mode(mode)
        .build(&server)
        .await?;
    let code = r#"const r = await tools.exec_command({cmd:"printf 'start\\nend\\n'"}); text(r.event_call_id);"#;
    let mut progress = ev_assistant_message("progress", "[end](mekugi:run/r1#L2)");
    progress["item"]["phase"] = json!("commentary");
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-1"),
            ev_custom_tool_call("first", "exec", code),
            ev_completed("resp-1"),
        ]),
    )
    .await;
    let follow = responses::mount_sse_once(
        &server,
        sse(vec![
            progress,
            ev_assistant_message("initial", "observed"),
            ev_completed("resp-2"),
        ]),
    )
    .await;
    initial.submit_turn("first run").await?;
    let first = custom_tool_output_items(&follow.single_request(), "first");
    let id = text_item(&first, 1);
    assert!(id.starts_with("exec-"));
    assert!(initial.codex.can_preview_run(id));
    assert!(text_item(&first, 0).contains("[r1] exit 0"));
    if reset {
        initial.codex.submit(Op::Compact { reload: None }).await?;
        wait_for_event(&initial.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
    }
    let path = initial.codex.rollout_path().context("rollout")?;
    initial.codex.shutdown_and_wait().await?;
    let history = initial
        .thread_store
        .load_latest_model_context(LoadThreadHistoryParams {
            thread_id: initial.session_configured.thread_id,
            include_archived: true,
        })
        .await?;
    initial.codex = initial
        .thread_manager
        .resume_thread_with_history(
            initial.config.clone(),
            InitialHistory::Resumed(ResumedHistory {
                history_revision: None,
                conversation_id: history.thread_id,
                history: Arc::new(history.items),
                rollout_path: Some(path.clone()),
            }),
            initial.thread_manager.auth_manager(),
            ClientMcpExtensions::default(),
        )
        .await?
        .thread;
    assert!(initial.codex.can_preview_run(id));
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-3"),
            ev_custom_tool_call("second", "exec", code),
            ev_completed("resp-3"),
        ]),
    )
    .await;
    let links = format!(
        "[before](mekugi:run/r1#L1-L2) [now](mekugi:run/r2) [old](mekugi:run/{id}) \
         `[example](mekugi:run/r2)` [unknown](mekugi:run/r77)"
    );
    let next = responses::mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("final", &links),
            ev_completed("resp-4"),
        ]),
    )
    .await;
    initial.submit_turn("compare a new run").await?;
    let second = custom_tool_output_items(&next.single_request(), "second");
    assert!(text_item(&second, 0).contains("[r2] exit 0"), "{second:?}");
    let new_id = text_item(&second, 1);
    assert_ne!(id, new_id);
    let (records, _, _) = RolloutRecorder::load_rollout_items(&path).await?;
    let messages = records
        .iter()
        .filter_map(|record| {
            let text = match (mode, record) {
                (
                    ThreadHistoryMode::Legacy,
                    RolloutItem::EventMsg(EventMsg::AgentMessage(message)),
                ) => &message.message,
                (
                    ThreadHistoryMode::Paginated,
                    RolloutItem::EventMsg(EventMsg::ItemCompleted(event)),
                ) => {
                    let TurnItem::AgentMessage(message) = &event.item else {
                        return None;
                    };
                    let [codex_protocol::items::AgentMessageContent::Text { text }] =
                        message.content.as_slice()
                    else {
                        return None;
                    };
                    text
                }
                _ => return None,
            };
            text.contains("mekugi:run/").then(|| text.clone())
        })
        .collect::<Vec<_>>();
    let expected = links
        .replacen("run/r1#", &format!("run/{id}#"), 1)
        .replacen("run/r2)", &format!("run/{new_id})"), 1);
    assert_eq!(
        messages,
        vec![format!("[end](mekugi:run/{id}#L2)"), expected.clone()]
    );
    // Completion is also the handoff to a parent with its own handle space.
    let handoff = records.iter().rev().find_map(|record| match record {
        RolloutItem::EventMsg(EventMsg::TurnComplete(event)) => event.last_agent_message.as_deref(),
        _ => None,
    });
    assert_eq!(handoff, Some(expected.as_str()));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_survives_cell_yield_and_repeated_command_waits() -> Result<()> {
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[])
        .with_config(|config| {
            config.features.enable(Feature::TokenBudget).unwrap();
        })
        .build(&server)
        .await?;
    let gate = test.workspace_path("continue");
    std::fs::write(&gate, "hold")?;
    let code = r#"// @exec: {"yield_time_ms": 1}
const started = await tools.exec_command({cmd:"printf 'one\\ntwo\\nthree\\n'; exit 9", background:true});
while (await fs.readFile("continue","utf8") === "hold") await tools.get_context_remaining({});
const {results:[tail]} = await tools.wait_for({max_output_tokens:2});
text([tail.exit_code, tail.output]);
const reread = await tools.wait_for({session_ids:[started.session_id], max_output_tokens:100});
text(reread.results[0].output);
"#;
    let follow = mount_code_mode_turn(&server, code).await;
    test.submit_turn("wait for the gate").await?;
    let first = custom_tool_output_items(&follow.single_request(), "call-1");
    let cell = extract_running_cell_id(text_item(&first, 0));
    std::fs::write(&gate, "go")?;
    let wait = responses::mount_function_call_agent_response(
        &server,
        "call-2",
        &json!({"cell_id":cell,"yield_time_ms":10000}).to_string(),
        "wait",
    )
    .await;
    test.submit_turn("collect the result").await?;
    let items = function_tool_output_items(&wait.completion.single_request(), "call-2");
    assert_eq!(text_item(&items, 1), "[r1] exit 9 tail L2-L3\no\nthree\n");
    assert_eq!(text_item(&items, 2), "[r1] exit 9\none\ntwo\nthree\n");
    Ok(())
}

#[test_case(&[]; "server")]
#[test_case(&[Feature::CodeModeHostOutputTruncation]; "client")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_run_control_survives_zero_body_budget(disabled: &'static [Feature]) -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn_with_builder(
        &server,
        "clip the body",
        r#"// @exec: {"max_output_tokens":0}
const r = await tools.exec_command({cmd:"printf 'too much output to fit'"});
text(r.output);
"#,
        code_mode_test_builder(disabled),
    )
    .await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert!(text_item(&items, 0).contains("[r1] exit 0"), "{items:?}");
    assert!(!json!(items).to_string().contains("too much output"));
    Ok(())
}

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
const wait = tools.wait_for({session_ids: [job.session_id]});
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
    let items = custom_tool_output_items(&request, "call-1");
    assert!(text_item(&items, 0).contains("Runs: [r1] exit 0 [r2:2] exit 0\n"));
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
const wait = async (ids, max_output_tokens) =>
  (await tools.wait_for({session_ids: ids, max_output_tokens})).results.map(
    r => [session_ids.indexOf(r.session_id), r.exit_code, r.output,
          r.truncated, r.original_token_count, r.returned_token_count,
          r.event_call_id === [a, b][session_ids.indexOf(r.session_id)].event_call_id]);
const first = wait([a.session_id]);
await fs.writeFile("a","done");
text(await first);
const remaining = wait();
await fs.writeFile("b","done");
text(await remaining);
text(await wait());
text(await wait(session_ids, 2));
text(await wait(session_ids, 4));
"#).await?;
    let request = mock.single_request();
    let items = custom_tool_output_items(&request, "call-1");
    let values = (1..=5)
        .map(|index| serde_json::from_str::<Value>(text_item(&items, index)))
        .collect::<Result<Vec<_>, _>>()?;
    let a = json!([0, 7, "alpha", false, 2, 2, true]);
    let clipped = json!([0, 7, "lpha", true, 2, 1, true]);
    let b = json!([1, 0, "beta", false, 1, 1, true]);
    assert_eq!(
        values,
        vec![
            json!([a]),
            json!([b]),
            json!([]),
            json!([clipped, b]),
            json!([a, b])
        ]
    );
    assert!(text_item(&items, 0).contains("Runs: [r1] exit 7 [r2:2] exit 0\n"));
    assert!(command_notices(&request).is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nonzero_exit_returns_ready_results_and_leaves_peers_collectable() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "check the builds", r#"
const launch = cmd => tools.exec_command({cmd, background:true});
const good = await launch("printf ok");
await tools.wait_for({session_ids:[good.session_id]});
const slow = await launch("while [ ! -f finish ]; do sleep .01; done; printf done");
const bad = await launch("while [ ! -f fail ]; do sleep .01; done; printf error; exit 7");
const first = tools.wait_for({});
await fs.writeFile("fail", "");
const batch = await first;
const reread = await tools.wait_for({session_ids:[slow.session_id, bad.session_id, good.session_id]});
await fs.writeFile("finish", "");
const last = await tools.wait_for({});
for (const r of [batch, reread, last]) {
  text([r.wake_reason, r.results.map(x => [x.exit_code, x.output]),
        r.pending.map(x => x.session_id === slow.session_id)]);
}
"#).await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    let values = (1..=3)
        .map(|index| serde_json::from_str::<Value>(text_item(&items, index)))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        values,
        vec![
            json!(["command_failed", [[7, "error"]], [true]]),
            json!(["command_failed", [[7, "error"], [0, "ok"]], [true]]),
            json!(["completed", [[0, "done"]], []]),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_batches_and_rejects_polling() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "collect a terminal batch", r#"
const term = await tools.exec_command({
  cmd:"for i in 1 2 3; do printf part$i; done; printf 'prompt>'; while [ ! -f finish ]; do sleep .01; done; printf 'got yes'",
  tty:true
});
const session_ids = [term.session_id];
const bad = await Promise.allSettled([
  tools.exec_command({cmd:"false", yield_time_ms:1}),
  tools.wait_for({session_ids, yield_time_ms:1}),
  tools.wait_for({session_ids:[term.session_id,-1]}),
  tools.wait_for({session_ids, after:"1h", at:"2099-01-01T00:00:00Z"}),
  tools.wait_for({session_ids, at:"2000-01-01T00:00:00Z"}),
  tools.wait_for({session_ids:[], after:"1h"}),
  tools.wait_for({session_ids, reason:" "}),
  tools.wait_for({after:"1h"}),
]);
await fs.writeFile("finish", "");
const [answer] = (await tools.wait_for({session_ids})).results;
text([term.output, bad.map(p=>p.status), answer.output, answer.exit_code,
      term.event_call_id === answer.event_call_id, term.status, answer.status]);
"#).await?;
    let items = custom_tool_output_items(&mock.single_request(), "call-1");
    assert_eq!(
        serde_json::from_str::<Value>(text_item(&items, 1))?,
        json!([
            "part1part2part3prompt>",
            vec!["rejected"; 8],
            "part1part2part3prompt>got yes",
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
        let run = result["run"].as_str().context("launch alias")?;
        let items = custom_tool_output_items(&started.single_request(), "call-1");
        let slot = if i == 0 { "" } else { ":2" };
        assert!(text_item(&items, 0).contains(&format!("[{run}{slot}] session {}", job[0])));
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
const {results:[r]} = await tools.wait_for({session_ids:[job.session_id]});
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
const empty = await tools.wait_for({{}});
if (empty.results.length || empty.pending.length) throw Error("unrelated cell selected");
const {{results:[r]}} = await tools.wait_for({{session_ids:[{id}]}});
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
async fn slow_foreground_command_reports_a_wait_until_it_ends() -> Result<()> {
    use codex_protocol::protocol::LiveActivityEvent;
    use codex_protocol::protocol::LiveActivityKind;

    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let command = "while [ ! -f release ]; do sleep .01; done";
    mount_code_mode_turn(
        &server,
        &format!(r#"await tools.exec_command({{cmd:"true"}}); await tools.exec_command({{cmd:"{command}"}});"#),
    )
    .await;
    test.start_text_turn("run it").await?;
    let started = wait_for_event(&test.codex, |ev| {
        matches!(
            ev,
            EventMsg::LiveActivity(LiveActivityEvent::Started { .. })
        )
    })
    .await;
    let EventMsg::LiveActivity(LiveActivityEvent::Started {
        activity_id,
        kind,
        commands,
        ..
    }) = started
    else {
        unreachable!("filtered above")
    };
    assert_eq!(
        (kind, commands),
        (
            LiveActivityKind::ForegroundCommand,
            vec![command.to_owned()]
        )
    );
    std::fs::write(test.cwd_path().join("release"), "")?;
    wait_for_event(&test.codex, |ev| {
        matches!(ev, EventMsg::LiveActivity(LiveActivityEvent::Completed { activity_id: id }) if *id == activity_id)
    })
    .await;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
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
const r = await tools.wait_for({session_ids:[job.session_id],after:"1h"});
text([r.wake_reason, r.waited_ms >= 30000, r.results.length, r.pending.length,
      r.pending[0].session_id === job.session_id, r.pending[0].status, "output_tail" in r.pending[0]]);
"#).await;
    test.start_text_turn("wait for this job").await?;
    wait_for_event(&test.codex, |ev| {
        matches!(
            ev,
            EventMsg::LiveActivity(LiveActivityEvent::Started {
                kind: LiveActivityKind::CommandWait,
                commands,
                ..
            }) if commands == &["printf waiting; sleep 60"]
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
async fn silent_pending_wait_reports_the_original_run_without_quoting_its_tail() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (test, started) = run_code_mode_turn(&server, "start a terminal", r#"
const job = await tools.exec_command({cmd:"printf private; while [ ! -f finish ]; do sleep .01; done", tty:true, background:true});
text(job.session_id);
"#).await?;
    let start = custom_tool_output_items(&started.single_request(), "call-1");
    let id = text_item(&start, 1).parse::<i32>()?;
    let code = format!("await tools.wait_for({{session_ids:[{id}]}});");
    responses::mount_sse_once(
        &server,
        sse(vec![
            ev_custom_tool_call("silent", "exec", &code),
            ev_completed("wait"),
        ]),
    )
    .await;
    let wait = responses::mount_sse_once(&server, sse(vec![ev_completed("done")])).await;
    test.submit_turn("wait without printing").await?;
    std::fs::write(test.workspace_path("finish"), "")?;
    let items = custom_tool_output_items(&wait.single_request(), "silent");
    assert_eq!(items.len(), 1);
    assert!(
        text_item(&items, 0).contains(&format!("Runs: [r1] session {id} interactive")),
        "{items:?}"
    );
    assert!(!text_item(&items, 0).contains("private"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_pty_prompt_wakes_wait_and_preserves_the_transcript() -> Result<()> {
    let server = responses::start_mock_server().await;
    let (_, mock) = run_code_mode_turn(&server, "collect a background terminal", r#"
await tools.exec_command({cmd:"printf prompt; while [ ! -f finish ]; do sleep .01; done; printf done", tty:true, background:true});
const wait = () => tools.wait_for({});
const batch = await wait();
text([batch.wake_reason, batch.pending[0].status, batch.pending[0].output_tail]);
await fs.writeFile("finish", "");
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
        tool: "wait_for",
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
await tools.wait_for({session_ids:[job.session_id],after:"1h"});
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
const {{results:[r]}} = await tools.wait_for({{session_ids:[{id}]}});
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
        "[r1] exit 0\nsurvived"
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

#[test_case("-d"; "delete")]
#[test_case("-D"; "force_delete")]
#[test_case("--delete"; "long_delete")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn branch_cleanup_keeps_only_residual_edits(flag: &str) -> Result<()> {
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let root = test.cwd_path().canonicalize()?;
    fixture_git(&root, &["init"])?;
    fs::write(root.join("tracked"), "original\n")?;
    fixture_git(&root, &["add", "tracked"])?;
    fixture_git(&root, &["commit", "-m", "initial"])?;
    fixture_git(
        &root,
        &["worktree", "add", "-b", "fix/task", ".worktrees/task"],
    )?;

    // Reproduce an overlapping removal deterministically, without giving
    // the command scanner a separate worktree hint.
    fs::write(
        root.join("cleanup"),
        "git worktree remove .worktrees/task && echo edited > tracked\n",
    )?;
    let cmd = format!(
        "export HOME=\"$PWD\" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1; \
         sh cleanup && git -C ~ branch {flag} fix/task"
    );
    assert_shell_edit(&server, &test, &cmd, "tracked").await?;
    assert!(!root.join(".worktrees/task").exists());
    Ok(())
}

#[test_case("git rebase upstream"; "plain")]
#[test_case(r#"GIT_EDITOR=true git rebase "$base""#; "editor_and_variable")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rebase_integration_keeps_only_agent_edits(command: &str) -> Result<()> {
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let root = test.cwd_path().canonicalize()?;
    fixture_git(&root, &["init", "-b", "upstream"])?;
    fixture_git(&root, &["config", "user.name", "Fixture"])?;
    fixture_git(&root, &["config", "user.email", "test@example.invalid"])?;
    fixture_git(&root, &["commit", "--allow-empty", "-m", "base"])?;
    fixture_git(&root, &["branch", "topic"])?;
    fs::write(root.join("incoming"), "upstream\n")?;
    fixture_git(&root, &["add", "incoming"])?;
    fixture_git(&root, &["commit", "-m", "upstream"])?;
    fixture_git(&root, &["switch", "topic"])?;
    fs::write(root.join("local"), "topic\n")?;
    fixture_git(&root, &["add", "local"])?;
    fixture_git(&root, &["commit", "-m", "topic"])?;

    let cmd = format!(
        "export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1; \
         base=upstream; {command} && echo authored > local"
    );
    assert_shell_edit(&server, &test, &cmd, "local").await?;
    assert_eq!(fs::read(root.join("incoming"))?, b"upstream\n");
    assert_eq!(fs::read(root.join("local"))?, b"authored\n");
    Ok(())
}

async fn assert_shell_edit(
    server: &MockServer,
    test: &TestCodex,
    cmd: &str,
    path: &str,
) -> Result<()> {
    let mock = mount_code_mode_turn(
        server,
        &format!("text(await tools.exec_command({}));", json!(cmd)),
    )
    .await;
    test.submit_turn("Run the Git operation.").await?;
    let output = custom_tool_output_items(&mock.single_request(), "call-1");
    let dir = codex_protocol::shell_environment::change_history_path(
        test.codex_home_path(),
        test.session_configured.session_id,
    );
    let entries = codex_change_history::ChangeHistoryStore::open_existing(dir)?.list_entries()?;
    assert_eq!(entries.len(), 1, "{output:?}");
    assert_eq!(entries[0].exit_code, Some(0), "{output:?}");
    assert!(!entries[0].has_incomplete_coverage);
    assert_eq!(entries[0].file_paths, [path]);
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
