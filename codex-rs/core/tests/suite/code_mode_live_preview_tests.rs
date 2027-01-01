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
use codex_protocol::protocol::PatchApplyUpdatedEvent;
use pretty_assertions::assert_eq;
use serde_json::json;
use tonic::body::Body;
use tower::service_fn;

fn gated_exec<const N: usize>(
    call: &str,
    prefix: &str,
    tails: [&str; N],
) -> (Vec<StreamingSseChunk>, [oneshot::Sender<()>; N]) {
    let delta = |text: &str| {
        json!({
            "type":"response.custom_tool_call_input.delta", "call_id":call, "delta":text
        })
    };
    let mut chunks = vec![StreamingSseChunk {
        gate: None,
        body: sse(vec![
            ev_response_created(call),
            json!({"type":"response.output_item.added","item":{
                "type":"custom_tool_call","id":"ctc","call_id":call,"name":"exec","input":""
            }}),
            delta(prefix),
        ]),
    }];
    let mut source = prefix.to_owned();
    let gates = std::array::from_fn(|index| {
        let (send, gate) = oneshot::channel();
        source.push_str(tails[index]);
        let mut events = vec![delta(tails[index])];
        if index + 1 == N {
            events.push(ev_custom_tool_call(call, "exec", &source));
            events.push(ev_completed(call));
        }
        chunks.push(StreamingSseChunk {
            gate: Some(gate),
            body: sse(events),
        });
        send
    });
    (chunks, gates)
}

fn end_turn() -> Vec<StreamingSseChunk> {
    vec![StreamingSseChunk {
        gate: None,
        body: sse(vec![
            ev_assistant_message("finished", "done"),
            ev_completed("done"),
        ]),
    }]
}

async fn start_edit(test: &TestCodex) -> Result<()> {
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
    Ok(())
}

#[test_case::test_case(Some(4_000); "idle_deadline")]
#[test_case::test_case(None; "provider_completes")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn response_wait_after_tool(idle_timeout: Option<u64>) -> Result<()> {
    use codex_protocol::protocol::LiveActivityEvent;
    skip_if_no_network!(Ok(()));
    let (release, gate) = oneshot::channel();
    let chunks = vec![
        StreamingSseChunk {
            gate: None,
            body: sse(vec![
                ev_response_created("first"),
                ev_custom_tool_call(
                    "quick",
                    "exec",
                    r#"text(await tools.exec_command({cmd:"echo finished"}))"#,
                ),
            ]),
        },
        StreamingSseChunk {
            gate: Some(gate),
            body: sse(vec![ev_completed("first")]),
        },
    ];
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .with_config(move |config| {
            config.model_provider.stream_idle_timeout_ms = idle_timeout;
            config.model_provider.stream_max_retries = Some(1);
        })
        .build_with_streaming_server(&server)
        .await?;
    start_edit(&test).await?;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::ItemCompleted(item)
        if matches!(item.item, TurnItem::CommandExecution(_)))
    })
    .await;
    wait_for_event(&test.codex, |event| {
        matches!(
            event,
            EventMsg::LiveActivity(LiveActivityEvent::ResponseWaitStarted)
        )
    })
    .await;
    assert_eq!(server.requests().await.len(), 1);
    if idle_timeout.is_none() {
        release.send(()).unwrap();
    }
    wait_for_event(&test.codex, |event| {
        matches!(
            event,
            EventMsg::LiveActivity(LiveActivityEvent::ResponseWaitEnded)
        )
    })
    .await;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    let requests = server.requests().await;
    assert_eq!(requests.len(), 2);
    let followup: serde_json::Value = serde_json::from_slice(&requests[1])?;
    let items = followup["input"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item["type"] == "custom_tool_call_output" && item["call_id"] == "quick")
            .count(),
        1
    );
    test.codex.shutdown_and_wait().await?;
    server.shutdown().await;
    Ok(())
}

async fn next_frame(test: &TestCodex, call: &str) -> PatchApplyUpdatedEvent {
    let event = wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::PatchApplyUpdated(_) | EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_))
            || matches!(event, EventMsg::ItemCompleted(item) if matches!(item.item, TurnItem::FileChange(_)))
    }).await;
    let EventMsg::PatchApplyUpdated(frame) = event else {
        panic!("expected preview before execution or end of turn, got {event:?}");
    };
    assert_eq!(frame.call_id, call);
    frame
}

async fn next_draft(test: &TestCodex, call: &str) -> HashMap<std::path::PathBuf, FileChange> {
    let frame = next_frame(test, call).await;
    assert!(!frame.complete);
    frame.changes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_data_withdraws_a_growing_write_before_dispatch() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "draft";
    const BASE: &str = "mode=off\nworkers=2\n";
    const PREFIX: &str = r#"const path="settings.ini"; const old=await fs.readFile(path,"utf8");
await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma"#;
    const SHELL: &str =
        r#"") + (await tools.exec_command({cmd:"printf x >> dispatched; printf z"})).output"#;
    let (chunks, [continue_input, finish_replacement, dispatch]) =
        gated_exec(CALL, PREFIX, ["nual", SHELL, ");"]);
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .build_with_streaming_server(&server)
        .await?;
    let file = test.cwd_path().join("settings.ini");
    let dispatched = test.cwd_path().join("dispatched");
    fs::write(&file, BASE)?;
    start_edit(&test).await?;

    let changes = next_draft(&test, CALL).await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing provisional update: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=ma\n"));
    assert!(!unified_diff.contains("-workers=2"));
    assert_eq!(fs::read_to_string(&file)?, BASE);
    continue_input.send(()).unwrap();
    let changes = next_draft(&test, CALL).await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing growing replacement: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=manual\n"));
    assert!(unified_diff.contains(" workers=2\n"));
    assert_eq!(fs::read_to_string(&file)?, BASE);
    finish_replacement.send(()).unwrap();
    assert!(next_draft(&test, CALL).await.is_empty());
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
    snapshot_reads: Arc<AtomicUsize>,
    sampled: tokio::sync::Notify,
}

async fn observed_provider() -> Result<Arc<SharedTestSession>> {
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
    Ok(Arc::new(SharedTestSession {
        host,
        session,
        snapshot_reads,
        sampled: tokio::sync::Notify::new(),
    }))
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
        Box::pin(async move {
            self.host.preview(source, stored_values, fs).await?;
            self.sampled.notify_one();
            Ok(())
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn load_keeps_one_committed_snapshot_through_completion() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "edit-using-load";
    const BASE: &str = "mode=off\nworkers=2\n";
    const PREFIX: &str = r#"const path=load("target"); const old=await fs.readFile(path,"utf8");
await fs.writeFile(path, old.replace(/mode=.+/, "mode=ma"#;
    let (chunks, [grow, dispatch]) = gated_exec(CALL, PREFIX, ["nual", "\"));"]);
    let (server, _) = start_streaming_sse_server(vec![
        vec![StreamingSseChunk {
            gate: None,
            body: sse(vec![
                ev_response_created("seed"),
                ev_custom_tool_call("seed", "exec", r#"store("target", "a.ini");"#),
                ev_completed("seed"),
            ]),
        }],
        chunks,
        end_turn(),
    ])
    .await;

    let provider = observed_provider().await?;
    let session = Arc::clone(&provider.session);
    let snapshot_reads = Arc::clone(&provider.snapshot_reads);
    let test = code_mode_test_builder(&[Feature::CodeModeHost])
        .with_thread_manager(|manager| manager.with_code_mode_session_provider(provider))
        .build_with_streaming_server(&server)
        .await?;
    let original = test.cwd_path().join("a.ini");
    let current = test.cwd_path().join("b.ini");
    fs::write(&original, BASE)?;
    fs::write(&current, BASE)?;
    start_edit(&test).await?;

    let assert_a_preview = async |expected| -> Result<()> {
        let changes = next_draft(&test, CALL).await;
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
                fs_pauses_cell_deadline: true,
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
    let settled = next_frame(&test, CALL).await;
    assert!(settled.complete);
    assert!(matches!(settled.changes.get(Path::new("a.ini")),
        Some(FileChange::Update { unified_diff, .. }) if unified_diff.contains("+mode=manual\n")));
    assert_eq!(snapshot_reads.load(Ordering::Relaxed), 1);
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
    let (chunks, [grow, dispatch]) = gated_exec(CALL, prefix, ["nual", suffix]);
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .build_with_streaming_server(&server)
        .await?;
    let file = test.cwd_path().join("settings.ini");
    fs::write(&file, BASE)?;
    start_edit(&test).await?;

    let changes = next_draft(&test, CALL).await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing first edit preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=$&ma\n"), "{unified_diff}");
    assert!(!unified_diff.contains("-workers=2"), "{unified_diff}");
    assert_eq!(fs::read_to_string(&file)?, BASE);

    grow.send(()).unwrap();
    let changes = next_draft(&test, CALL).await;
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("settings.ini"))
    else {
        anyhow::bail!("missing second edit preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=$&manual\n"), "{unified_diff}");
    assert_eq!(fs::read_to_string(&file)?, BASE);

    dispatch.send(()).unwrap();
    let settled = next_frame(&test, CALL).await;
    assert!(settled.complete);
    assert_eq!(settled.changes, changes);
    use codex_protocol::protocol::LiveActivityEvent::*;
    use codex_protocol::protocol::LiveActivityKind::*;
    let mut activities = Vec::new();
    wait_for_event(&test.codex, |event| {
        if let EventMsg::LiveActivity(activity) = event {
            activities.push(activity.clone());
        }
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert!(
        matches!(
            activities.as_slice(),
            [
                DraftFinished { call_id },
                Started { activity_id: read, kind: FsRead, .. },
                Completed { activity_id: read_end },
                Started { activity_id: write, kind: FsEdit, .. },
                Completed { activity_id: write_end },
            ] if call_id == CALL && read == read_end && write == write_end
        ),
        "{activities:?}"
    );
    assert_eq!(fs::read_to_string(&file)?, expected);
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[test_case::test_case(
    r#"try { await utils.replaceFile("malformed.ini", "mode=off", "mode=on"); }
catch (error) { if (error.code !== "ERR_ENCODING_INVALID_ENCODED_DATA") throw error; }
await utils.replaceFile("replacement.ini", "mode=off", "mode=ma"#,
    "nual", "\");", "mode=manual\n\u{FFFD}\n"; "complete_malformed_edit"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("replacement.ini", "mode=off", "mode=ma"#,
    r#"nual");
await utils.replaceFile("malformed.ini", "mode=off", "mode=ma"#,
    "nual\");", "mode=off\n\u{FFFD}\n"; "growing_malformed_literal"
)]
#[test_case::test_case(
    r#"await utils.replaceFile("replacement.ini", "mode=off", "mode=ma"#,
    r#"nual");
await utils.replaceFile("malformed.ini", s => utils.replaceText(s, "mode=off", "mode=ma"#,
    "nual\"));", "mode=off\n\u{FFFD}\n"; "growing_malformed_transform"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replace_file_previews_no_change_for_invalid_utf8(
    prefix: &str,
    middle: &str,
    suffix: &str,
    expected: &str,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "malformed-edit-draft";
    // The match is valid text away from the malformed byte. The control file
    // holds a literal U+FFFD, which is valid UTF-8 and must stay editable.
    const MALFORMED: &[u8] = b"mode=off\n\xff\n";
    const REPLACEMENT: &str = "mode=off\n\u{FFFD}\n";
    let (chunks, [grow, dispatch]) = gated_exec(CALL, prefix, [middle, suffix]);
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .build_with_streaming_server(&server)
        .await?;
    let malformed = test.cwd_path().join("malformed.ini");
    let replacement = test.cwd_path().join("replacement.ini");
    fs::write(&malformed, MALFORMED)?;
    fs::write(&replacement, REPLACEMENT)?;
    start_edit(&test).await?;

    let changes = next_draft(&test, CALL).await;
    assert_eq!(
        changes.keys().collect::<Vec<_>>(),
        vec![&std::path::PathBuf::from("replacement.ini")],
        "{changes:?}"
    );
    let Some(FileChange::Update { unified_diff, .. }) = changes.get(Path::new("replacement.ini"))
    else {
        anyhow::bail!("missing control preview: {changes:?}");
    };
    assert!(unified_diff.contains("+mode=ma\n"), "{unified_diff}");
    grow.send(()).unwrap();
    let updated = next_draft(&test, CALL).await;
    assert_eq!(updated.len(), 1);
    assert!(matches!(updated.get(Path::new("replacement.ini")),
        Some(FileChange::Update { unified_diff, .. }) if unified_diff.contains("+mode=manual\n")));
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_growing_content_change_admits_its_resolved_target() -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "mixed";
    const PREFIX: &str = r#"
await fs.rename("source", "moved");
await fs.mkdir("dir");
await fs.copyFile("moved", "dir/copy");
await fs.chmod("dir/copy", 0o600);
await fs.rm("old");
await utils.replaceFile("whole", "before", "after");
"#;
    let line = "z".repeat(8192);
    let (chunks, [empty, same, closed, stream, grow, second, dispatch]) = gated_exec(
        CALL,
        PREFIX,
        [
            r#"await fs.writeFile("whole", ""#,
            "after",
            r#"\ncontext\n"); await fs.writeFile("closed", "one shot""#,
            r#");
const data = await fs.readFile("dir/copy", "utf8");
await fs.writeFile("result.new", data + "part"#,
            &line,
            r#""); await fs.writeFile("later", "started"#,
            r#" now"); await fs.writeFile("result.new", "final");"#,
        ],
    );
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let provider = observed_provider().await?;
    let observer = Arc::clone(&provider);
    let test = code_mode_test_builder(&[Feature::CodeModeHost])
        .with_thread_manager(|manager| manager.with_code_mode_session_provider(provider))
        .build_with_streaming_server(&server)
        .await?;
    let root = test.cwd_path();
    fs::write(root.join("source"), "from overlay ")?;
    fs::write(root.join("old"), "old")?;
    fs::write(root.join("whole"), "before\ncontext\n")?;
    start_edit(&test).await?;

    // Wait for each negative prefix to actually reach the isolated worker.
    // Any wrongly published frame will be first in the queue below.
    for gate in [empty, same, closed, stream] {
        tokio::time::timeout(Duration::from_secs(10), observer.sampled.notified()).await?;
        gate.send(()).unwrap();
    }
    let first = next_draft(&test, CALL).await;
    assert_eq!(
        first,
        HashMap::from([(
            "result.new".into(),
            FileChange::Add {
                content: "from overlay part".into(),
            }
        )])
    );
    grow.send(()).unwrap();
    let grown = next_draft(&test, CALL).await;
    assert_eq!(
        grown,
        HashMap::from([(
            "result.new".into(),
            FileChange::Add {
                content: format!("from overlay part{line}"),
            }
        )])
    );
    second.send(()).unwrap();
    let mut both = next_draft(&test, CALL).await;
    assert_eq!(
        both.remove(Path::new("later")),
        Some(FileChange::Add {
            content: "started".into()
        })
    );
    assert_eq!(both, grown);
    assert!(!root.join("result.new").exists());
    assert!(!root.join("moved").exists());
    assert_eq!(fs::read_to_string(root.join("source"))?, "from overlay ");
    assert_eq!(fs::read_to_string(root.join("whole"))?, "before\ncontext\n");

    dispatch.send(()).unwrap();
    let settled = next_frame(&test, CALL).await;
    assert!(settled.complete);
    assert_eq!(
        settled.changes,
        HashMap::from([
            (
                "result.new".into(),
                FileChange::Add {
                    content: "final".into()
                }
            ),
            (
                "later".into(),
                FileChange::Add {
                    content: "started now".into()
                }
            ),
        ])
    );
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert!(!root.join("source").exists());
    assert!(!root.join("old").exists());
    assert_eq!(fs::read_to_string(root.join("moved"))?, "from overlay ");
    assert_eq!(fs::read_to_string(root.join("whole"))?, "after\ncontext\n");
    assert_eq!(fs::read_to_string(root.join("closed"))?, "one shot");
    assert_eq!(fs::read_to_string(root.join("result.new"))?, "final");
    assert_eq!(fs::read_to_string(root.join("later"))?, "started now");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shell_only_replay_never_previews_or_executes_the_shell() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let (chunks, [dispatch]) = gated_exec(
        "shell",
        r#"await tools.exec_command({cmd:"printf once >> ran"});"#,
        ["\n"],
    );
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let provider = observed_provider().await?;
    let observer = Arc::clone(&provider);
    let test = code_mode_test_builder(&[Feature::CodeModeHost])
        .with_thread_manager(|manager| manager.with_code_mode_session_provider(provider))
        .build_with_streaming_server(&server)
        .await?;
    start_edit(&test).await?;
    tokio::time::timeout(Duration::from_secs(10), observer.sampled.notified()).await?;
    let path = test.cwd_path().join("ran");
    assert!(!path.exists());
    dispatch.send(()).unwrap();
    wait_for_event(&test.codex, |event| {
        assert!(!matches!(event, EventMsg::PatchApplyUpdated(_)));
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(fs::read_to_string(path)?, "once");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[test_case::test_case("cancel")]
#[test_case::test_case("supersede")]
#[test_case::test_case("failed")]
#[test_case::test_case("different_call")]
#[test_case::test_case("revert")]
#[test_case::test_case("stream_error")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfirmed_drafts_withdraw_without_completion(end: &str) -> Result<()> {
    skip_if_no_network!(Ok(()));
    const CALL: &str = "unfinished";
    const PREFIX: &str = r#"await fs.writeFile("draft", "text"#;
    let source = format!(r#"{PREFIX}"); await fs.rm("draft");"#);
    let (mut chunks, [release]) = gated_exec(CALL, PREFIX, [""]);
    // The authoritative done item can carry unsampled final input.
    let mut events = match end {
        "cancel" | "stream_error" => vec![],
        "supersede" => vec![
            serde_json::json!({"type":"response.output_item.added","item":{
                "type":"custom_tool_call","id":"other","call_id":"other","name":"exec","input":""
            }}),
            ev_custom_tool_call("other", "exec", "text(1)"),
        ],
        "failed" => {
            let mut done = ev_custom_tool_call(CALL, "exec", &format!("{PREFIX}\");"));
            done["item"]["status"] = json!("failed");
            vec![done]
        }
        "different_call" => vec![ev_custom_tool_call(
            "other",
            "exec",
            &format!("{PREFIX}\");"),
        )],
        "revert" => vec![ev_custom_tool_call(CALL, "exec", &source)],
        _ => unreachable!(),
    };
    if end != "stream_error" {
        events.push(ev_completed(CALL));
    }
    chunks[1].body = sse(events);
    let (server, _) = start_streaming_sse_server(vec![chunks, end_turn()]).await;
    let test = code_mode_test_builder(&[])
        .with_code_mode_host_program(codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?)
        .build_with_streaming_server(&server)
        .await?;
    start_edit(&test).await?;
    assert!(!next_draft(&test, CALL).await.is_empty());
    if end == "cancel" {
        test.codex.submit(Op::Interrupt).await?;
    } else {
        release.send(()).unwrap();
    }
    assert!(next_draft(&test, CALL).await.is_empty());
    wait_for_event(&test.codex, |event| {
        assert!(!matches!(event, EventMsg::PatchApplyUpdated(_)));
        if matches!(end, "cancel" | "supersede" | "stream_error") {
            assert!(!matches!(event, EventMsg::ItemCompleted(item) if matches!(item.item, TurnItem::FileChange(_))));
        }
        matches!(event, EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_))
    }).await;
    if matches!(end, "cancel" | "supersede" | "revert" | "stream_error") {
        assert!(!test.cwd_path().join("draft").exists());
    }
    test.codex.shutdown_and_wait().await?;
    Ok(())
}
