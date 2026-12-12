//! Pause the provider, not the renderer: no real tool has been dispatched.

use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use codex_code_mode::CodeModePreviewFs;
use codex_code_mode::CodeModeSession;
use codex_code_mode::CodeModeSessionProvider;
use codex_code_mode::CodeModeSessionProviderFuture;
use codex_code_mode::CodeModeSessionResultFuture;
use codex_code_mode::ExecuteRequest;
use codex_code_mode::GrpcCodeModeSessionProvider;
use codex_code_mode::NoopCodeModeSessionDelegate;
use codex_code_mode::RuntimeResponse;
use codex_code_mode::grpc::HostProcess;
use codex_code_mode::grpc::HostRole;
use codex_code_mode::grpc::PREVIEW_RPC_PATH;
use codex_code_mode::grpc::StoredValuesSnapshot;
use codex_protocol::protocol::FileChange;
use pretty_assertions::assert_eq;
use serde_json::json;
use tonic::body::Body;
use tower::service_fn;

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

struct SharedTestSession {
    host: GrpcCodeModeSessionProvider,
    session: Arc<dyn CodeModeSession>,
}

impl CodeModeSessionProvider for SharedTestSession {
    fn create_session(&self) -> CodeModeSessionProviderFuture<'_> {
        Box::pin(async { Ok(Arc::clone(&self.session)) })
    }

    fn preview<'a>(
        &'a self,
        source: String,
        stored_values: Option<StoredValuesSnapshot>,
        fs: &'a mut dyn CodeModePreviewFs,
    ) -> CodeModeSessionResultFuture<'a, ()> {
        self.host.preview(source, stored_values, fs)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn load_uses_one_committed_snapshot_until_the_draft_is_withdrawn() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "edit-using-load";
    const BASE: &str = "mode=off\nworkers=2\n";
    const PREFIX: &str = r#"const path=load("target"); const old=await fs.readFile(path,"utf8");
await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma"#;
    let source = format!("{PREFIX}nual\"));");
    let delta = |text: &str| json!({"type":"response.custom_tool_call_input.delta", "call_id":CALL, "delta":text});
    let (grow, after_first_frame) = oneshot::channel();
    let (dispatch, after_second_frame) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        vec![StreamingSseChunk {
            gate: None,
            body: sse(vec![
                ev_response_created("seed"),
                ev_custom_tool_call("seed", "exec", r#"store("target", "a.ini");"#),
                ev_completed("seed"),
            ]),
        }],
        vec![
            StreamingSseChunk {
                gate: None,
                body: sse(vec![
                    ev_response_created("draft"),
                    json!({"type":"response.output_item.added","item":{
                        "type":"custom_tool_call","id":"ctc","call_id":CALL,"name":"exec","input":""
                    }}),
                    delta(PREFIX),
                ]),
            },
            StreamingSseChunk {
                gate: Some(after_first_frame),
                body: sse(vec![delta("nual")]),
            },
            StreamingSseChunk {
                gate: Some(after_second_frame),
                body: sse(vec![
                    delta("\"));"),
                    ev_custom_tool_call(CALL, "exec", &source),
                    ev_completed("draft"),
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

    let program = codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?;
    let live_host = Arc::new(HostProcess::new(program.clone(), HostRole::Execution));
    let worker = Arc::new(HostProcess::new(program, HostRole::Preview));
    let snapshot_reads = Arc::new(AtomicUsize::new(0));
    let reads = Arc::clone(&snapshot_reads);
    let host = GrpcCodeModeSessionProvider::with_transport(service_fn(
        move |request: http::Request<Body>| {
            let path = request.uri().path();
            if path.ends_with("/GetStoredValuesSnapshot") {
                reads.fetch_add(1, Ordering::Relaxed);
            }
            if path == PREVIEW_RPC_PATH {
                worker.send(request)
            } else {
                live_host.send(request)
            }
        },
    ));
    let session = host.create_session().await.map_err(anyhow::Error::msg)?;
    let provider = Arc::new(SharedTestSession {
        host,
        session: Arc::clone(&session),
    });
    let test = code_mode_test_builder(&[Feature::CodeModeHost])
        .with_thread_manager(|manager| manager.with_code_mode_session_provider(provider))
        .build_with_streaming_server(&server)
        .await?;
    let original = test.cwd_path().join("a.ini");
    let current = test.cwd_path().join("b.ini");
    fs::write(&original, BASE)?;
    fs::write(&current, BASE)?;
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
    let assert_a_preview = async |expected| -> Result<()> {
        let changes = next_frame().await;
        let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("a.ini")) else {
            anyhow::bail!("preview did not use the captured path: {changes:?}");
        };
        assert!(unified_diff.contains(expected), "{unified_diff}");
        assert_eq!(changes.len(), 1);
        assert_eq!(fs::read_to_string(&original)?, BASE);
        assert_eq!(fs::read_to_string(&current)?, BASE);
        Ok(())
    };
    assert_a_preview("+mode=ma\n").await?;
    // A separate real cell commits while the draft is still open.
    let commit = session
        .execute(
            ExecuteRequest {
                tool_call_id: "update-path".into(),
                enabled_tools: vec![],
                source: r#"store("target", "b.ini");"#.into(),
                yield_time_ms: None,
                max_output_tokens: None,
            },
            Arc::new(NoopCodeModeSessionDelegate),
            /*preempt*/ None,
        )
        .await
        .map_err(anyhow::Error::msg)?
        .initial_response()
        .await
        .map_err(anyhow::Error::msg)?;
    assert!(
        matches!(
            commit,
            RuntimeResponse::Result {
                error_text: None,
                ..
            }
        ),
        "{commit:?}"
    );
    grow.send(()).unwrap();
    assert_a_preview("+mode=manual\n").await?;
    assert_eq!(snapshot_reads.load(Ordering::Relaxed), 1);
    dispatch.send(()).unwrap();
    let withdrew_before_effect = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::PatchApplyUpdated(frame) if frame.call_id == CALL && frame.changes.is_empty() => {
            Some(true)
        }
        EventMsg::ItemCompleted(item) if matches!(item.item, TurnItem::FileChange(_)) => {
            Some(false)
        }
        _ => None,
    })
    .await;
    assert!(withdrew_before_effect);
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::ItemCompleted(item) if matches!(item.item, TurnItem::FileChange(_)))
    }).await;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(fs::read_to_string(original)?, BASE);
    assert_eq!(fs::read_to_string(current)?, "mode=manual\nworkers=2\n");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[test_case::test_case(
    r#"const path="settings.ini"; const old=await fs.readFile(path,"utf8");
await fs.writeFile(path, utils.replaceText(old, "mode=off", "mode=$&ma"#,
    "\"));", "mode=$&manual\nworkers=2\n"; "replace_text"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("settings.ini", "mode=off", "mode=$&ma"#,
    "\");", "mode=$&manual\nworkers=2\n"; "replace_file_literal"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("settings.ini", s => utils.replaceText(s, "mode=off", "mode=$&ma"#,
    "\"));", "mode=$&manual\nworkers=2\n"; "replace_file_transform"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("settings.ini", "mode=off", "mode=$&ma"#,
    "\"); throw new Error('abort');", "mode=off\nworkers=2\n"; "throw_after_write"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edit_helpers_stream_live_diff_and_settle_on_dispatch(
    prefix: &str,
    suffix: &str,
    expected: &str,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "edit-helper-draft";
    const BASE: &str = "mode=off\nworkers=2\n";
    let source = format!("{prefix}nual{suffix}");
    let delta = |text: &str| {
        json!({
            "type":"response.custom_tool_call_input.delta", "call_id": CALL, "delta": text
        })
    };
    let (grow, wait_for_first) = oneshot::channel();
    let (dispatch, wait_for_second) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        vec![
            StreamingSseChunk {
                gate: None,
                body: sse(vec![
                    ev_response_created("writing"),
                    json!({"type":"response.output_item.added","item":{
                        "type":"custom_tool_call","id":"ctc","call_id":CALL,"name":"exec","input":""
                    }}),
                    delta(prefix),
                ]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_first),
                body: sse(vec![delta("nual")]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_second),
                body: sse(vec![
                    delta(suffix),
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
        anyhow::bail!("missing first edit preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=$&ma\n"), "{unified_diff}");
    assert!(!unified_diff.contains("-workers=2"), "{unified_diff}");
    assert_eq!(fs::read_to_string(&file)?, BASE);

    grow.send(()).unwrap();
    let changes = next_frame().await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing second edit preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=$&manual\n"), "{unified_diff}");
    assert_eq!(fs::read_to_string(&file)?, BASE);

    dispatch.send(()).unwrap();
    assert!(next_frame().await.is_empty());
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(fs::read_to_string(&file)?, expected);
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[test_case::test_case(
    r#"try { await utils.replaceFile("malformed.ini", "mode=off", "mode=on"); }
catch (error) { if (error.code !== "ERR_ENCODING_INVALID_ENCODED_DATA") throw error; }
await utils.replaceFile("replacement.ini", "mode=off", "mode=ma"#,
    "\");", "mode=manual\n\u{FFFD}\n"; "complete_malformed_edit"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("replacement.ini", "mode=off", "mode=manual");
await utils.replaceFile("malformed.ini", "mode=off", "mode=ma"#,
    "\");", "mode=off\n\u{FFFD}\n"; "growing_malformed_literal"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("replacement.ini", "mode=off", "mode=manual");
await utils.replaceFile("malformed.ini", s => utils.replaceText(s, "mode=off", "mode=ma"#,
    "\"));", "mode=off\n\u{FFFD}\n"; "growing_malformed_transform"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replace_file_previews_no_change_for_invalid_utf8(
    prefix: &str,
    suffix: &str,
    expected: &str,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "malformed-edit-draft";
    // The match is valid text away from the malformed byte. The control file
    // holds a literal U+FFFD, which is valid UTF-8 and must stay editable.
    const MALFORMED: &[u8] = b"mode=off\n\xff\n";
    const REPLACEMENT: &str = "mode=off\n\u{FFFD}\n";
    let source = format!("{prefix}nual{suffix}");
    let delta = |text: &str| {
        json!({
            "type":"response.custom_tool_call_input.delta", "call_id": CALL, "delta": text
        })
    };
    let (dispatch, wait_for_preview) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        vec![
            StreamingSseChunk {
                gate: None,
                body: sse(vec![
                    ev_response_created("writing"),
                    json!({"type":"response.output_item.added","item":{
                        "type":"custom_tool_call","id":"ctc","call_id":CALL,"name":"exec","input":""
                    }}),
                    delta(prefix),
                ]),
            },
            StreamingSseChunk {
                gate: Some(wait_for_preview),
                body: sse(vec![
                    delta(&format!("nual{suffix}")),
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
    let malformed = test.cwd_path().join("malformed.ini");
    let replacement = test.cwd_path().join("replacement.ini");
    fs::write(&malformed, MALFORMED)?;
    fs::write(&replacement, REPLACEMENT)?;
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

    let changes = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::PatchApplyUpdated(frame) if frame.call_id == CALL => Some(frame.changes.clone()),
        _ => None,
    })
    .await;
    assert_eq!(
        changes.keys().collect::<Vec<_>>(),
        vec![&std::path::PathBuf::from("replacement.ini")],
        "{changes:?}"
    );
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("replacement.ini"))
    else {
        anyhow::bail!("missing control preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=ma"), "{unified_diff}");
    assert_eq!(fs::read(&malformed)?, MALFORMED);
    assert_eq!(fs::read_to_string(&replacement)?, REPLACEMENT);

    dispatch.send(()).unwrap();
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(fs::read(&malformed)?, MALFORMED);
    // A caught malformed edit allows the control write to commit. An
    // uncaught exception rolls back the earlier control write.
    assert_eq!(fs::read_to_string(&replacement)?, expected);
    test.codex.shutdown_and_wait().await?;
    Ok(())
}
