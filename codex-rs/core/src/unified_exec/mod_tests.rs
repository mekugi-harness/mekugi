use super::process::OutputDrainPolicy;
use super::*;
use crate::codex_thread::BackgroundTerminalInfo;
use crate::sandboxing::SandboxPermissions;
use crate::session::session::Session;
use crate::session::tests::make_session_and_context;
use crate::session::turn_context::TurnContext;
use crate::tools::context::ExecCommandToolOutput;
use crate::unified_exec::WriteStdinRequest;
use crate::unified_exec::output::CapturedStream;
use codex_exec_server::ExecProcess;
use codex_exec_server::ExecProcessEventReceiver;
use codex_exec_server::ExecProcessFuture;
use codex_exec_server::ExecServerError;
use codex_exec_server::ProcessId;
use codex_exec_server::ProcessSignal;
use codex_exec_server::ReadResponse;
use codex_exec_server::StartedExecProcess;
use codex_exec_server::WriteResponse;
use codex_exec_server::WriteStatus;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_output_truncation::TruncationPolicy;
use core_test_support::skip_if_no_remote_env;
use core_test_support::skip_if_sandbox;
use core_test_support::test_codex::test_env as remote_test_env;
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::sync::watch;
use tokio::time::Duration;
use tokio::time::Instant;

async fn test_session_and_turn() -> (Arc<Session>, Arc<TurnContext>) {
    let (session, turn) = make_session_and_context().await;
    (Arc::new(session), Arc::new(turn))
}

async fn exec_command(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    cmd: &str,
    collection_ms: u64,
    workdir: Option<PathBuf>,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    exec_command_with_tty(
        session,
        turn,
        /*call_id*/ "call",
        cmd,
        collection_ms,
        workdir,
        /*tty*/ true,
    )
    .await
}

fn test_exec_request(command: Vec<String>, cwd: AbsolutePathBuf) -> ExecRequest<'static> {
    ExecRequest {
        command,
        cwd: cwd.into(),
        env: std::env::vars().collect(),
        exec_server_env_config: None,
        shell_snapshot: None,
    }
}

async fn exec_command_with_tty(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    call_id: &str,
    cmd: &str,
    collection_ms: u64,
    workdir: Option<PathBuf>,
    tty: bool,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    let manager = &session.services.unified_exec_manager;
    let _reservation = manager.reserve_process_id().await;
    let process_id = _reservation.id();
    #[allow(deprecated)]
    let cwd = workdir
        .as_ref()
        .map_or_else(|| turn.cwd.clone(), |workdir| turn.cwd.join(workdir));
    let command = vec!["bash".to_string(), "-lc".to_string(), cmd.to_string()];
    let request = test_exec_request(command.clone(), cwd.clone());

    let process = Arc::new(
        manager
            .open_session_with_prepared_exec_env(
                process_id,
                request,
                /*tool_ctx*/ None,
                tty,
                Default::default(),
                turn.initial_environments
                    .primary()
                    .expect("turn environment")
                    .environment()
                    .as_ref(),
            )
            .await?,
    );
    let context = UnifiedExecContext::new(
        Arc::clone(session),
        crate::session::step_context::StepContext::for_test(Arc::clone(turn)),
        tokio_util::sync::CancellationToken::new(),
        call_id.to_string(),
    );
    let started_at = Instant::now();
    let process_started_alive = !process.has_exited() && process.exit_code().is_none();
    if process_started_alive {
        let entry = ProcessEntry {
            process: Arc::clone(&process),
            call_id: context.call_id.clone(),
            turn_id: turn.sub_id.clone(),
            process_id,
            cwd: cwd.clone().into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            hook_command: cmd.to_string(),
            tty,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .primary()
                    .expect("turn environment"),
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            session: Arc::downgrade(session),
            last_used: started_at,
        };
        manager
            .process_store
            .lock()
            .await
            .processes
            .insert(process_id, entry);
    }

    let deadline = started_at + Duration::from_millis(collection_ms);
    let collected_output = UnifiedExecProcessManager::collect_output_until_deadline(
        process.output_handles(),
        Some(session.subscribe_elicitation_pause_state()),
        deadline,
    )
    .await;
    let wall_time = Instant::now().saturating_duration_since(started_at);
    let collected = CapturedStream::from(&collected_output);
    let has_exited = process.has_exited();
    let exit_code = process.exit_code();
    let response_process_id = if process_started_alive && !has_exited {
        Some(process_id)
    } else {
        manager.release_process(process_id, &process).await;
        None
    };
    if response_process_id.is_some()
        && let Some(entry) = manager
            .process_store
            .lock()
            .await
            .processes
            .get_mut(&process_id)
    {
        entry
            .initial_exec_command_active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    Ok(ExecCommandToolOutput {
        details: Default::default(),
        event_call_id: context.call_id,
        chunk_id: generate_chunk_id(),
        wall_time,
        raw_output: collected,
        truncation_policy: turn.model_info().truncation_policy.into(),
        max_output_tokens: None,
        process_id: response_process_id,
        exit_code,
        hook_command: Some(cmd.to_string()),
        tool_cwd: None,
        truncated_output_dir: None,
    })
}

struct BlockingTerminateExecProcess {
    process_id: ProcessId,
    terminate_started: watch::Sender<bool>,
    allow_terminate: Arc<Notify>,
    fail_terminate: bool,
    wake_tx: watch::Sender<u64>,
}

impl BlockingTerminateExecProcess {
    async fn read(&self) -> Result<ReadResponse, codex_exec_server::ExecServerError> {
        Ok(ReadResponse {
            chunks: Vec::new(),
            next_seq: 1,
            exited: false,
            exit_code: None,
            closed: false,
            failure: None,
            sandbox_denied: false,
        })
    }

    async fn write(&self) -> Result<WriteResponse, codex_exec_server::ExecServerError> {
        Ok(WriteResponse {
            status: WriteStatus::Accepted,
        })
    }

    async fn terminate(&self) -> Result<(), codex_exec_server::ExecServerError> {
        let _ = self.terminate_started.send(true);
        self.allow_terminate.notified().await;
        if self.fail_terminate {
            return Err(ExecServerError::Closed);
        }
        Ok(())
    }
}

impl ExecProcess for BlockingTerminateExecProcess {
    fn process_id(&self) -> &ProcessId {
        &self.process_id
    }

    fn subscribe_wake(&self) -> watch::Receiver<u64> {
        self.wake_tx.subscribe()
    }

    fn subscribe_events(&self) -> ExecProcessEventReceiver {
        ExecProcessEventReceiver::empty()
    }

    fn read(
        &self,
        _after_seq: Option<u64>,
        _max_bytes: Option<usize>,
        _wait_ms: Option<u64>,
    ) -> ExecProcessFuture<'_, ReadResponse> {
        Box::pin(BlockingTerminateExecProcess::read(self))
    }

    fn write(&self, _chunk: Vec<u8>) -> ExecProcessFuture<'_, WriteResponse> {
        Box::pin(BlockingTerminateExecProcess::write(self))
    }

    fn signal(&self, _signal: ProcessSignal) -> ExecProcessFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn terminate(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(BlockingTerminateExecProcess::terminate(self))
    }
}

async fn blocking_terminate_unified_process(
    process_id: i32,
    terminate_started: watch::Sender<bool>,
    allow_terminate: Arc<Notify>,
    fail_terminate: bool,
) -> anyhow::Result<Arc<UnifiedExecProcess>> {
    let (wake_tx, _wake_rx) = watch::channel(0);
    Ok(Arc::new(
        UnifiedExecProcess::from_exec_server_started(
            StartedExecProcess {
                process: Arc::new(BlockingTerminateExecProcess {
                    process_id: process_id.to_string().into(),
                    terminate_started,
                    allow_terminate,
                    fail_terminate,
                    wake_tx,
                }),
                sandbox_type: None,
            },
            OutputDrainPolicy::WaitForOutputClosure,
            Default::default(),
        )
        .await?,
    ))
}

async fn write_stdin(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    process_id: i32,
    input: &str,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    let manager = &session.services.unified_exec_manager;
    let terminal = manager.resolve_terminal(process_id).await?;
    manager
        .write_stdin(
            &UnifiedExecContext::new(
                Arc::clone(session),
                crate::session::step_context::StepContext::for_test(Arc::clone(turn)),
                tokio_util::sync::CancellationToken::new(),
                "write".to_string(),
            ),
            WriteStdinRequest {
                terminal: &terminal,
                input,
                max_output_tokens: None,
                truncation_policy: TruncationPolicy::Tokens(10_000),
                interaction_event: None,
            },
        )
        .await
}

#[test_case::test_case(false; "cancelled after review")]
#[test_case::test_case(true; "accepted after review")]
#[tokio::test]
async fn final_write_delivery_requires_an_accepted_response(accept: bool) -> anyhow::Result<()> {
    use crate::tools::context::{ToolCallSource, ToolEnvironments, ToolInvocation, ToolPayload};
    use crate::tools::handlers::WriteStdinHandler;
    use crate::tools::registry::ToolExecutor;

    skip_if_sandbox!(Ok(()));
    let (session, turn) = test_session_and_turn().await;
    let launch = exec_command(
        &session,
        &turn,
        "stty -echo; printf ready; read word; printf done",
        250,
        None,
    )
    .await?;
    let id = launch.process_id.unwrap();
    let terminal = session
        .services
        .unified_exec_manager
        .resolve_terminal(id)
        .await?;
    let payload = ToolPayload::Function {
        arguments: serde_json::json!({"session_id":id,"chars":"yes\n"}).to_string(),
    };
    let reply = WriteStdinHandler
        .handle(ToolInvocation {
            session: Arc::clone(&session),
            step_context: crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
            turn,
            cancellation_token: tokio_util::sync::CancellationToken::new(),
            call_id: "answer".into(),
            tool_name: codex_tools::ToolName::plain("write_stdin"),
            source: ToolCallSource::Direct,
            payload: payload.clone(),
            native_call: None,
            environments: ToolEnvironments::Terminal(terminal.clone()),
        })
        .await
        .expect("write");
    assert!(terminal.completion_review().initialized());
    assert!(reply.log_output().contains("done"));
    let collected = terminal.process.delivery.collected();
    tokio::pin!(collected);
    assert!(
        futures::poll!(&mut collected).is_pending(),
        "review alone cannot decide delivery"
    );
    if accept {
        let result = reply.code_mode_result(&payload).into_json();
        assert_eq!(result["output"], "done");
    }
    drop(reply);
    assert_eq!(collected.await, accept);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_persists_across_requests() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();

    let open_shell = exec_command(
        &session, &turn, "bash -i", /*collection_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let process_id = open_shell.process_id.expect("expected process_id");
    assert_eq!(
        session.list_background_terminals().await,
        vec![BackgroundTerminalInfo {
            item_id: "call".to_string(),
            process_id: process_id.to_string(),
            turn_id: turn.sub_id.clone(),
            command: "bash -i".to_string(),
            cwd: cwd.into(),
        }]
    );

    write_stdin(
        &session,
        &turn,
        process_id,
        "export CODEX_INTERACTIVE_SHELL_VAR=codex\n",
    )
    .await?;

    let out_2 = write_stdin(
        &session,
        &turn,
        process_id,
        "echo $CODEX_INTERACTIVE_SHELL_VAR\n",
    )
    .await?;
    assert!(
        out_2
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "expected environment variable output"
    );

    assert!(
        !session
            .terminate_background_terminal(process_id, Some(("different-turn", "call")))
            .await
    );
    assert_eq!(session.list_background_terminals().await.len(), 1);
    assert!(
        session
            .terminate_background_terminal(process_id, Some((&turn.sub_id, "call")))
            .await
    );
    assert!(
        !session
            .terminate_background_terminal(process_id, Some((&turn.sub_id, "call")))
            .await
    );
    assert!(session.list_background_terminals().await.is_empty());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_stop_does_not_terminate_a_reused_process_id() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;
    let old = exec_command_with_tty(
        &session,
        &turn,
        "original-call",
        "cat",
        /*collection_ms*/ 250,
        /*workdir*/ None,
        /*tty*/ true,
    )
    .await?;
    let process_id = old.process_id.expect("running original command");
    let saved = session.list_background_terminals().await.remove(0);
    let old_invocation = Some((saved.turn_id.as_str(), saved.item_id.as_str()));
    assert!(
        session
            .terminate_background_terminal(process_id, old_invocation)
            .await
    );

    // Test allocation advances monotonically; rewind so this retired ID is
    // chosen again, as the production allocator may do.
    session
        .services
        .unified_exec_manager
        .process_store
        .lock()
        .await
        .last_deterministic_id = process_id - 1;
    let replacement = exec_command_with_tty(
        &session,
        &turn,
        "replacement-call",
        "while IFS= read -r line; do printf 'replacement:%s\\n' \"$line\"; done",
        /*collection_ms*/ 250,
        /*workdir*/ None,
        /*tty*/ true,
    )
    .await?;
    assert_eq!(replacement.process_id, Some(process_id));

    assert!(
        !session
            .terminate_background_terminal(process_id, old_invocation)
            .await
    );
    let output = write_stdin(&session, &turn, process_id, "still running\n").await?;
    assert!(
        output
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("replacement:still running")
    );
    assert!(
        session
            .terminate_background_terminal(process_id, Some((&turn.sub_id, "replacement-call")))
            .await
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_unified_exec_sessions() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;

    let shell_a = exec_command(
        &session, &turn, "bash -i", /*collection_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let session_a = shell_a.process_id.expect("expected process id");

    write_stdin(
        &session,
        &turn,
        session_a,
        "export CODEX_INTERACTIVE_SHELL_VAR=codex\n",
    )
    .await?;

    let out_2 = exec_command(
        &session,
        &turn,
        "echo $CODEX_INTERACTIVE_SHELL_VAR",
        /*collection_ms*/ 2_500,
        /*workdir*/ None,
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        out_2.process_id.is_none(),
        "short command should not report a process id if it exits quickly"
    );
    assert!(
        !out_2
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "short command should run in a fresh shell"
    );

    let out_3 = write_stdin(
        &session,
        &turn,
        shell_a.process_id.expect("expected process id"),
        "echo $CODEX_INTERACTIVE_SHELL_VAR\n",
    )
    .await?;
    assert!(
        out_3
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "session should preserve state"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_pause_blocks_yield_timeout() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;
    let elicitation = session.services.elicitations.register();

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        drop(elicitation);
    });

    let started = tokio::time::Instant::now();
    let response = exec_command(
        &session,
        &turn,
        "sleep 1 && echo unified-exec-done",
        /*collection_ms*/ 250,
        /*workdir*/ None,
    )
    .await?;

    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "pause should block the unified exec yield timeout"
    );
    assert!(
        response
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("unified-exec-done"),
        "exec_command should wait for output after the pause lifts"
    );
    assert!(
        response.process_id.is_none(),
        "completed command should not leave a background process"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reusing_completed_process_returns_unknown_process() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;

    let open_shell = exec_command(
        &session, &turn, "bash -i", /*collection_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let process_id = open_shell.process_id.expect("expected process id");

    tokio::time::timeout(Duration::from_secs(/*secs*/ 10), async {
        let response = write_stdin(&session, &turn, process_id, "exit\n").await?;
        assert!(response.process_id.is_none());
        anyhow::Ok(())
    })
    .await??;

    let err = write_stdin(&session, &turn, process_id, "unavailable")
        .await
        .expect_err("expected unknown process error");

    match err {
        UnifiedExecError::UnknownProcessId { process_id: err_id } => {
            assert_eq!(err_id, process_id, "process id should match request");
        }
        other => panic!("expected UnknownProcessId, got {other:?}"),
    }

    assert!(
        session
            .services
            .unified_exec_manager
            .process_store
            .lock()
            .await
            .processes
            .is_empty()
    );

    Ok(())
}

#[test_case::test_case(false; "confirmed")]
#[test_case::test_case(true; "unconfirmed")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminating_initial_exec_command_records_user_intent(
    fail_terminate: bool,
) -> anyhow::Result<()> {
    let (session, turn) = test_session_and_turn().await;
    let manager = &session.services.unified_exec_manager;
    let _reservation = manager.reserve_process_id().await;
    let process_id = _reservation.id();
    let (terminate_started_tx, mut terminate_started_rx) = watch::channel(false);
    let allow_terminate = Arc::new(Notify::new());
    let process = blocking_terminate_unified_process(
        process_id,
        terminate_started_tx,
        Arc::clone(&allow_terminate),
        fail_terminate,
    )
    .await?;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    manager.process_store.lock().await.processes.insert(
        process_id,
        ProcessEntry {
            process,
            call_id: "call".to_string(),
            turn_id: turn.sub_id.clone(),
            process_id,
            cwd: cwd.into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            hook_command: "sleep 60".to_string(),
            tty: true,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .primary()
                    .expect("turn environment"),
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            session: Arc::downgrade(&session),
            last_used: Instant::now(),
        },
    );

    let terminate_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session
                .terminate_background_terminal(process_id, /*expected_invocation*/ None)
                .await
        }
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        terminate_started_rx.wait_for(|started| *started),
    )
    .await
    .expect("terminate should start")
    .expect("terminate signal sender should stay open");
    let canceled = format!(
        "The user canceled exec session {process_id}. Do not restart the canceled operation without a new user request."
    );
    let developer_notices = async || {
        session
            .clone_history()
            .await
            .raw_items()
            .filter_map(|item| match item {
                ResponseItem::Message { role, content, .. } if role == "developer" => {
                    match content.as_slice() {
                        [ContentItem::InputText { text }] => Some(text.clone()),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(developer_notices().await, vec![canceled.clone()]);

    {
        let mut store = manager.process_store.lock().await;
        let entry = store
            .processes
            .get_mut(&process_id)
            .expect("process should remain stored until initial response returns");
        entry
            .initial_exec_command_active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    // Retain the release even if the sole termination waiter has not registered yet.
    allow_terminate.notify_one();
    let terminated = tokio::time::timeout(Duration::from_secs(2), terminate_task)
        .await
        .expect("terminate should finish")
        .expect("terminate task should not panic");
    assert_eq!(terminated, !fail_terminate);
    assert_eq!(
        manager
            .process_store
            .lock()
            .await
            .processes
            .contains_key(&process_id),
        fail_terminate
    );
    let mut expected = vec![canceled];
    if fail_terminate {
        expected.push(format!(
            "Termination of canceled exec session {process_id} was not confirmed: the executor termination request failed. Its native process or descendants may still be running."
        ));
    }
    assert_eq!(developer_notices().await, expected);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_terminate_records_single_cancellation_notice() -> anyhow::Result<()> {
    let (session, turn) = test_session_and_turn().await;
    let manager = &session.services.unified_exec_manager;
    let _reservation = manager.reserve_process_id().await;
    let process_id = _reservation.id();
    let (terminate_started_tx, mut terminate_started_rx) = watch::channel(false);
    let allow_terminate = Arc::new(Notify::new());
    let process = blocking_terminate_unified_process(
        process_id,
        terminate_started_tx,
        Arc::clone(&allow_terminate),
        /*fail_terminate*/ false,
    )
    .await?;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    manager.process_store.lock().await.processes.insert(
        process_id,
        ProcessEntry {
            process,
            call_id: "call".to_string(),
            turn_id: turn.sub_id.clone(),
            process_id,
            cwd: cwd.into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hook_command: "sleep 60".to_string(),
            tty: true,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .primary()
                    .expect("turn environment"),
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            session: Arc::downgrade(&session),
            last_used: Instant::now(),
        },
    );

    let first = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session
                .terminate_background_terminal(process_id, /*expected_invocation*/ None)
                .await
        }
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        terminate_started_rx.wait_for(|started| *started),
    )
    .await
    .expect("first terminate should start")
    .expect("terminate signal sender should stay open");

    let second = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session
                .terminate_background_terminal(process_id, /*expected_invocation*/ None)
                .await
        }
    });
    tokio::task::yield_now().await;

    allow_terminate.notify_one();
    let (first_terminated, second_terminated) =
        tokio::time::timeout(Duration::from_secs(2), async {
            (
                first.await.expect("first terminate should not panic"),
                second.await.expect("second terminate should not panic"),
            )
        })
        .await
        .expect("both terminates should finish");
    assert_eq!((first_terminated, second_terminated), (true, false));

    let canceled = format!(
        "The user canceled exec session {process_id}. Do not restart the canceled operation without a new user request."
    );
    let notices = session
        .clone_history()
        .await
        .raw_items()
        .filter_map(|item| match item {
            ResponseItem::Message { role, content, .. } if role == "developer" => {
                match content.as_slice() {
                    [ContentItem::InputText { text }] => Some(text.clone()),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(notices, vec![canceled]);

    Ok(())
}

#[test_case::test_case(false; "pipe")]
#[cfg_attr(target_os = "linux", test_case::test_case(true; "pty"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn completed_local_commands_preserve_exit_code(tty: bool) -> anyhow::Result<()> {
    let (_, turn) = make_session_and_context().await;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    let request = test_exec_request(
        vec!["bash".to_string(), "-lc".to_string(), "exit 17".to_string()],
        cwd,
    );
    let environment = codex_exec_server::Environment::default_for_tests();
    let process = UnifiedExecProcessManager::default()
        .open_session_with_prepared_exec_env(
            /*process_id*/ 1234,
            request,
            /*tool_ctx*/ None,
            tty,
            Default::default(),
            &environment,
        )
        .await?;

    if !process.has_exited() {
        let exit_signal = process.cancellation_token();
        assert!(
            tokio::time::timeout(Duration::from_secs(2), exit_signal.cancelled())
                .await
                .is_ok(),
            "process did not report exit within timeout"
        );
    }

    assert!(process.has_exited());
    assert_eq!(process.exit_code(), Some(17));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_uses_remote_exec_server_when_configured() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));
    skip_if_no_remote_env!(Ok(()));

    let remote_test_env = remote_test_env().await?;
    let request = test_exec_request(
        vec!["bash".to_string(), "-i".to_string()],
        remote_test_env.cwd().clone(),
    );

    let manager = UnifiedExecProcessManager::default();
    let process = manager
        .open_session_with_prepared_exec_env(
            /*process_id*/ 1234,
            request,
            /*tool_ctx*/ None,
            /*tty*/ true,
            Default::default(),
            remote_test_env.environment(),
        )
        .await?;

    process.write(b"printf 'remote-unified-exec\\n'\n").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let collected = UnifiedExecProcessManager::collect_output_until_deadline(
        process.output_handles(),
        /*pause_state*/ None,
        Instant::now() + Duration::from_millis(2_500),
    )
    .await
    .to_bytes_with_omission_marker();

    assert!(String::from_utf8_lossy(&collected).contains("remote-unified-exec"));
    Ok(())
}

#[tokio::test]
async fn stdin_approval_preserves_the_reviewed_terminal() -> anyhow::Result<()> {
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::state::ActiveTurn;
    use crate::tools::sandboxing::ToolError;
    use codex_features::Feature;
    use codex_protocol::config_types::ApprovalsReviewer;
    use codex_protocol::protocol::AskForApproval;
    use codex_protocol::protocol::EventMsg;
    use codex_protocol::protocol::ReviewDecision;

    skip_if_sandbox!(Ok(()));
    let (session, mut turn, events) = make_session_and_context_with_auth_and_config_and_rx(
        codex_login::CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            config.features.enable(Feature::WriteStdinApproval).unwrap();
            config.permissions.approval_policy =
                crate::config::Constrained::allow_any(AskForApproval::OnRequest);
            config.approvals_reviewer = ApprovalsReviewer::AutoReview;
        },
    )
    .await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let manager = &session.services.unified_exec_manager;
    let command = "while IFS= read -r line; do printf 'received:%s\\n' \"$line\"; done";
    let opened = exec_command(
        &session, &turn, command, /*collection_ms*/ 250, /*workdir*/ None,
    )
    .await?;
    let process_id = opened.process_id.expect("running terminal");
    let cwd = PathUri::parse("file:///C:/workspace")?;
    {
        let mut store = manager.process_store.lock().await;
        let entry = store.processes.get_mut(&process_id).unwrap();
        entry.permissions = TerminalPermissions::for_launch(
            turn.initial_environments
                .primary()
                .expect("turn environment"),
            TerminalSandboxSource::Native,
            SandboxPermissions::RequireEscalated,
            /*additional_permissions*/ None,
            /*internal_permissions*/ None,
        );
        entry.environment_id = "unselected-executor".to_string();
        entry.cwd = cwd.clone();
    }
    let original = manager.resolve_terminal(process_id).await?;
    assert_eq!(original.environment_id, "unselected-executor");
    let input = "rejected\n";
    let denied = write_stdin(&session, &turn, process_id, input).await;
    assert!(
        matches!(denied, Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
        if reason.contains("select it before retrying"))
    );
    Arc::make_mut(&mut Arc::get_mut(&mut turn).unwrap().config).approvals_reviewer =
        ApprovalsReviewer::User;
    assert!(matches!(
        write_stdin(&session, &turn, process_id, input).await,
        Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
            if reason.contains("select it before retrying")
    ));
    manager
        .process_store
        .lock()
        .await
        .processes
        .get_mut(&process_id)
        .unwrap()
        .environment_id = turn
        .initial_environments
        .primary()
        .unwrap()
        .selection
        .environment_id
        .clone();
    for (input, decision) in [
        ("rejected\n", ReviewDecision::denied("test denial")),
        ("accepted\n", ReviewDecision::Approved),
        ("replace\n", ReviewDecision::Approved),
    ] {
        let review = async {
            loop {
                let EventMsg::ExecApprovalRequest(approval) = events.recv().await?.msg else {
                    continue;
                };
                assert_eq!(
                    (
                        approval.call_id.as_str(),
                        approval.approval_id.as_deref(),
                        approval.cwd
                    ),
                    ("call", Some("write"), cwd.clone().into())
                );
                assert!(
                    original
                        .process
                        .interaction_lock()
                        .try_lock_owned()
                        .is_err()
                );
                if input == "replace\n" {
                    let replacement = super::process_tests::remote_process(
                        WriteStatus::Accepted,
                        /*terminate_error*/ None,
                    )
                    .await;
                    let mut store = manager.process_store.lock().await;
                    store.processes.get_mut(&process_id).unwrap().process = Arc::new(replacement);
                }
                session.notify_approval("write", decision).await;
                return anyhow::Ok(());
            }
        };
        let (result, reviewed) = tokio::time::timeout(Duration::from_secs(/*secs*/ 5), async {
            tokio::join!(write_stdin(&session, &turn, process_id, input), review)
        })
        .await?;
        reviewed?;
        match input {
            "rejected\n" => assert!(matches!(result, Err(UnifiedExecError::StdinApproval(_)))),
            "accepted\n" => {
                let output = result?.truncated_output(DEFAULT_MAX_OUTPUT_TOKENS);
                assert!(output.contains("received:accepted"), "{output}");
                assert!(!output.contains("received:rejected"), "{output}");
            }
            _ => assert!(
                matches!(result, Err(UnifiedExecError::UnknownProcessId { process_id: id }) if id == process_id)
            ),
        }
        assert!(original.process.interaction_lock().try_lock_owned().is_ok());
    }
    // Reusing the numeric ID must also reject a subsequent write to the original terminal.
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(turn),
        tokio_util::sync::CancellationToken::new(),
        "stale".to_string(),
    );
    let stale = manager
        .write_stdin(
            &context,
            WriteStdinRequest {
                terminal: &original,
                input: "stale\n",
                max_output_tokens: None,
                truncation_policy: TruncationPolicy::Tokens(10_000),
                interaction_event: None,
            },
        )
        .await;
    assert!(
        matches!(stale, Err(UnifiedExecError::UnknownProcessId { process_id: id }) if id == process_id)
    );
    original.process.terminate();
    assert!(
        session
            .terminate_background_terminal(process_id, /*expected_invocation*/ None)
            .await
    );
    Ok(())
}

/// A queued write observes strict review enabled on its captured step while waiting
/// for another terminal interaction to finish.
#[tokio::test]
async fn stdin_approval_observes_strict_review_enabled_while_queued() -> anyhow::Result<()> {
    use crate::session::step_context::StepContext;
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::tools::sandboxing::ToolError;
    use codex_features::Feature;

    skip_if_sandbox!(Ok(()));
    let (session, turn, _events) = make_session_and_context_with_auth_and_config_and_rx(
        codex_login::CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            config.features.enable(Feature::WriteStdinApproval).unwrap();
        },
    )
    .await;
    let manager = &session.services.unified_exec_manager;
    let opened = exec_command(
        &session, &turn, "cat", /*collection_ms*/ 250, /*workdir*/ None,
    )
    .await?;
    let process_id = opened.process_id.expect("running terminal");
    let terminal = manager.resolve_terminal(process_id).await?;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        StepContext::for_test(turn),
        tokio_util::sync::CancellationToken::new(),
        "write".to_string(),
    );
    let interaction = terminal.process.interaction_lock().lock_owned().await;
    let mut queued = Box::pin(manager.write_stdin(
        &context,
        WriteStdinRequest {
            terminal: &terminal,
            // NUL input must be rejected when strict review becomes required.
            input: "\0",
            max_output_tokens: None,
            truncation_policy: TruncationPolicy::Tokens(10_000),
            interaction_event: None,
        },
    ));
    let mut task_context = std::task::Context::from_waker(futures::task::noop_waker_ref());
    assert!(queued.as_mut().poll(&mut task_context).is_pending());
    context.step_context.turn.record_granted_permissions(
        codex_exec_server::LOCAL_ENVIRONMENT_ID,
        Default::default(),
        /*strict_auto_review*/ true,
    );
    drop(interaction);
    assert!(matches!(
        queued.await,
        Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
            if reason.contains("NUL byte")
    ));
    assert!(
        session
            .terminate_background_terminal(process_id, /*expected_invocation*/ None)
            .await
    );
    Ok(())
}
