//! Pause the provider, not the renderer: no real tool has been dispatched.

use super::*;
use codex_protocol::protocol::FileChange;
use pretty_assertions::assert_eq;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_data_withdraws_a_growing_write_before_dispatch() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "draft";
    const BASE: &str = "mode=off\nworkers=2\n";
    const PREFIX: &str = r#"const path="settings.ini"; const old=await fs.readFile(path,"utf8");
await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma"#;
    const SHELL: &str =
        r#"") + (await tools.exec_command({cmd:"printf x >> dispatched; printf z"})).output"#;
    let source = format!("{PREFIX}nual{SHELL});");
    let delta = |text: &str| {
        json!({
            "type":"response.custom_tool_call_input.delta", "call_id": CALL, "delta": text
        })
    };
    let (continue_input, wait_for_draft) = oneshot::channel();
    let (finish_replacement, wait_for_growth) = oneshot::channel();
    let (dispatch, wait_for_withdrawal) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        vec![
            StreamingSseChunk {
                gate: None,
                body: sse(vec![
                    ev_response_created("writing"),
                    json!({"type":"response.output_item.added","item":{
                        "type":"custom_tool_call","id":"ctc","call_id":CALL,"name":"exec","input":""
                    }}),
                    delta(PREFIX),
                ]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_draft),
                body: sse(vec![delta("nual")]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_growth),
                body: sse(vec![delta(SHELL)]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_withdrawal),
                body: sse(vec![
                    delta(");"),
                    ev_custom_tool_call(CALL, "exec", &source),
                    ev_completed("writing"),
                ]),
            },
        ],
        vec![StreamingSseChunk {
            gate: None,
            body: sse(vec![
                ev_assistant_message("finished", "done"),
                ev_completed("done"),
            ]),
        }],
    ])
    .await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .build_with_streaming_server(&server)
        .await?;
    let file = test.cwd_path().join("settings.ini");
    let dispatched = test.cwd_path().join("dispatched");
    fs::write(&file, BASE)?;
    let (sandbox_policy, permission_profile) =
        turn_permission_fields(PermissionProfile::workspace_write(), test.cwd_path());
    test.codex
        .start_or_steer_turn(
            TurnInputRequest::user_input(vec![UserInput::Text {
                text: "Change the mode.".into(),
                text_elements: vec![],
            }])
            .with_thread_settings(ThreadSettingsOverrides {
                approval_policy: Some(AskForApproval::Never),
                sandbox_policy: Some(sandbox_policy),
                permission_profile,
                ..Default::default()
            }),
        )
        .await?;

    let next_frame = || {
        wait_for_event_match(&test.codex, |event| match event {
            EventMsg::PatchApplyUpdated(frame) if frame.call_id == CALL => {
                Some(frame.changes.clone())
            }
            _ => None,
        })
    };
    let changes = next_frame().await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing provisional update: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=ma\n"));
    assert!(!unified_diff.contains("-workers=2"));
    assert_eq!(fs::read_to_string(&file)?, BASE);
    continue_input.send(()).unwrap();
    let changes = next_frame().await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing growing replacement: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=manual\n"));
    assert!(unified_diff.contains(" workers=2\n"));
    assert_eq!(fs::read_to_string(&file)?, BASE);
    finish_replacement.send(()).unwrap();
    assert!(next_frame().await.is_empty());
    assert!(!dispatched.exists());
    assert_eq!(fs::read_to_string(&file)?, BASE);

    dispatch.send(()).unwrap();
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(fs::read_to_string(dispatched)?, "x");
    assert_eq!(fs::read_to_string(file)?, "mode=manual\nworkers=2\nz");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}
