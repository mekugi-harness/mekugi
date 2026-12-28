use super::*;
use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;
use codex_exec_server::ExecOutputStream;
use pretty_assertions::assert_eq;
use tokio::sync::Notify;
use tokio::time::Duration;
use tokio::time::Instant;

#[test]
fn unified_exec_env_injects_defaults() {
    let env = apply_unified_exec_env(HashMap::new());
    let expected = HashMap::from([
        ("NO_COLOR".to_string(), "1".to_string()),
        ("TERM".to_string(), "dumb".to_string()),
        ("LANG".to_string(), "C.UTF-8".to_string()),
        ("LC_CTYPE".to_string(), "C.UTF-8".to_string()),
        ("LC_ALL".to_string(), "C.UTF-8".to_string()),
        ("COLORTERM".to_string(), String::new()),
        ("PAGER".to_string(), "cat".to_string()),
        ("GIT_PAGER".to_string(), "cat".to_string()),
        ("GH_PAGER".to_string(), "cat".to_string()),
        ("CODEX_CI".to_string(), "1".to_string()),
    ]);

    assert_eq!(env, expected);
}

#[test]
fn unified_exec_env_overrides_existing_values() {
    let mut base = HashMap::new();
    base.insert("NO_COLOR".to_string(), "0".to_string());
    base.insert("PATH".to_string(), "/usr/bin".to_string());

    let env = apply_unified_exec_env(base);

    assert_eq!(env.get("NO_COLOR"), Some(&"1".to_string()));
    assert_eq!(env.get("PATH"), Some(&"/usr/bin".to_string()));
}

#[tokio::test]
async fn deterministic_process_ids_are_not_reused_after_release() {
    let manager = UnifiedExecProcessManager::default();
    let first = manager.reserve_process_id().await;
    let first_id = first.id();
    drop(first);
    let second = manager.reserve_process_id().await;

    assert_eq!((first_id, second.id()), (1000, 1001));
}

#[tokio::test]
async fn deterministic_process_ids_are_not_reused_after_removal() {
    let manager = UnifiedExecProcessManager::default();
    let first = manager.reserve_process_id().await;
    let first_id = first.id();
    let _removed = manager
        .process_store
        .lock()
        .await
        .processes
        .remove(&first_id);
    drop(first);
    let second = manager.reserve_process_id().await;

    assert_eq!((first_id, second.id()), (1000, 1001));
}

#[test]
fn env_overlay_for_exec_server_keeps_runtime_changes_only() {
    let local_policy_env = HashMap::from([
        ("HOME".to_string(), "/client-home".to_string()),
        ("PATH".to_string(), "/client-path".to_string()),
        ("SHELL_SET".to_string(), "policy".to_string()),
        (
            CODEX_VERSION_ENV_VAR.to_string(),
            "client-version".to_string(),
        ),
        (
            CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
            "current-profile".to_string(),
        ),
    ]);
    let request_env = HashMap::from([
        ("HOME".to_string(), "/client-home".to_string()),
        ("PATH".to_string(), "/sandbox-path".to_string()),
        ("OpenAI_Federation_Rule_Id".to_string(), "rule".to_string()),
        ("SHELL_SET".to_string(), "policy".to_string()),
        ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
        (
            CODEX_VERSION_ENV_VAR.to_string(),
            "client-version".to_string(),
        ),
        (
            CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
            "current-profile".to_string(),
        ),
        (
            "CODEX_SANDBOX_NETWORK_DISABLED".to_string(),
            "1".to_string(),
        ),
    ]);

    assert_eq!(
        env_overlay_for_exec_server(&request_env, &local_policy_env),
        HashMap::from([
            ("PATH".to_string(), "/sandbox-path".to_string()),
            ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
            (
                CODEX_VERSION_ENV_VAR.to_string(),
                "client-version".to_string()
            ),
            (
                CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
                "current-profile".to_string(),
            ),
            (
                "CODEX_SANDBOX_NETWORK_DISABLED".to_string(),
                "1".to_string()
            ),
        ])
    );
}

#[test]
fn exec_env_policy_excludes_non_inheritable_and_runtime_variables() {
    let policy = ShellEnvironmentPolicy {
        r#set: HashMap::from([
            ("codex_version".to_string(), "stale-version".to_string()),
            (
                "codex_permission_profile".to_string(),
                "stale-profile".to_string(),
            ),
            (
                "openai_identity_token_file".to_string(),
                "/run/identity-token".to_string(),
            ),
            (
                "codex_plugin_metrics_output".to_string(),
                "/stale/sidecar".to_string(),
            ),
            ("KEEP".to_string(), "value".to_string()),
        ]),
        ..Default::default()
    };

    assert_eq!(
        exec_env_policy_from_shell_policy(&policy),
        codex_exec_server::ExecEnvPolicy {
            inherit: policy.inherit,
            ignore_default_excludes: policy.ignore_default_excludes,
            exclude: vec![
                CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
                CODEX_VERSION_ENV_VAR.to_string(),
                PLUGIN_METRICS_OUTPUT_ENV_VAR.to_string(),
            ],
            r#set: HashMap::from([("KEEP".to_string(), "value".to_string())]),
            include_only: Vec::new(),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn output_collection_stays_bounded_across_repeated_drains() {
    let output = OutputHandles {
        output_buffer: Arc::new(tokio::sync::Mutex::new(OutputBuffers::<10>::default())),
        output_notify: Arc::new(Notify::new()),
        output_closed: CancellationToken::new(),
        cancellation_token: CancellationToken::new(),
        collection_finished: CancellationToken::new(),
        drain_policy: OutputDrainPolicy::BoundedAfterExit,
    };
    let collect = UnifiedExecProcessManager::collect_output_until_deadline(
        &output,
        /*pause_state*/ None,
        Instant::now() + Duration::from_secs(5),
    );
    tokio::pin!(collect);

    let chunks: [&[u8]; 3] = [b"01234567", b"89ABCDEF", b"ghijklmnopq"];
    for chunk in chunks {
        output
            .output_buffer
            .lock()
            .await
            .push_chunk(ExecOutputStream::Stdout, chunk);
        output.output_notify.notify_waiters();
        assert!(futures::poll!(collect.as_mut()).is_pending());
        assert_eq!(output.output_buffer.lock().await.pending.total_bytes(), 0);
    }

    // Closure alone must wake the post-exit wait and drain the last bytes.
    output.cancellation_token.cancel();
    assert!(futures::poll!(collect.as_mut()).is_pending());
    output
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"rs");
    output.output_closed.cancel();

    let mut expected = HeadTailBuffer::<10>::default();
    expected.push_chunk(b"0123456789ABCDEFghijklmnopqrs");
    assert_eq!(collect.await, expected);
    assert_eq!(output.output_buffer.lock().await.transcript, expected);
}

#[tokio::test]
async fn output_collection_preserves_omissions_from_drained_buffer() {
    let mut buffered_output = OutputBuffers::<10>::default();
    buffered_output.push_chunk(ExecOutputStream::Stdout, &[b'a'; 10]);
    buffered_output.push_chunk(ExecOutputStream::Stdout, b"overflow");
    let mut expected = HeadTailBuffer::<10>::default();
    expected.push_chunk(&[b'a'; 10]);
    expected.push_chunk(b"overflow");
    let output_buffer = Arc::new(tokio::sync::Mutex::new(buffered_output));
    let output_notify = Arc::new(Notify::new());
    let output = OutputHandles {
        output_buffer,
        output_notify,
        output_closed: CancellationToken::new(),
        cancellation_token: CancellationToken::new(),
        collection_finished: CancellationToken::new(),
        drain_policy: OutputDrainPolicy::BoundedAfterExit,
    };

    output.output_closed.cancel();
    output.cancellation_token.cancel();
    let collected = UnifiedExecProcessManager::collect_output_until_deadline(
        &output,
        /*pause_state*/ None,
        Instant::now() + Duration::from_secs(1),
    )
    .await;

    assert_eq!(collected, expected);
}

#[tokio::test(start_paused = true)]
async fn output_collection_drains_final_chunk_arriving_before_exit_and_closure() {
    let output_buffer = Arc::new(tokio::sync::Mutex::new(OutputBuffers::<64>::default()));
    let output_notify = Arc::new(Notify::new());
    let cancellation_token = CancellationToken::new();
    let output = OutputHandles {
        output_buffer: Arc::clone(&output_buffer),
        output_notify: Arc::clone(&output_notify),
        output_closed: CancellationToken::new(),
        cancellation_token: cancellation_token.clone(),
        collection_finished: CancellationToken::new(),
        drain_policy: OutputDrainPolicy::BoundedAfterExit,
    };

    // Simulate a final chunk pushed into pending right before exit/closure
    // without a separate output_notify wake before the post-exit close wait.
    cancellation_token.cancel();
    let collect = UnifiedExecProcessManager::collect_output_until_deadline(
        &output,
        /*pause_state*/ None,
        Instant::now() + Duration::from_secs(1),
    );
    let produce = async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        output_buffer
            .lock()
            .await
            .push_chunk(ExecOutputStream::Stdout, b"final-chunk");
        output.output_closed.cancel();
    };

    let (collected, ()) = tokio::join!(collect, produce);
    assert_eq!(collected.to_bytes(), b"final-chunk");
}

#[tokio::test]
async fn failed_initial_end_for_unstored_process_uses_fallback_output() {
    let (session, turn, rx_event) = crate::session::tests::make_session_and_context_with_rx().await;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
        tokio_util::sync::CancellationToken::new(),
        "call-unified-denied".to_string(),
    );
    let environment = turn
        .initial_environments
        .primary()
        .expect("primary environment");
    let prepared = ParsedExecCommand::parse(r#"{"cmd":"echo before"}"#, &session, environment)
        .expect("parse command")
        .prepare(&context.step_context, ExecCommandLifetime::Interactive)
        .expect("prepare command");
    let reservation = session
        .services
        .unified_exec_manager
        .process_store
        .lock()
        .await
        .try_reserve(123)
        .expect("reserve 123");
    let request = ExecCommandRequest {
        prepared,
        reservation,
    };

    let output_buffer = Arc::new(tokio::sync::Mutex::new(OutputBuffers::default()));
    output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"PARTIAL_TRANSCRIPT");

    emit_failed_initial_exec_end_if_unstored(
        /*process_stored*/ false,
        Some(codex_protocol::sandbox::SandboxType::WindowsMxc),
        &context,
        &request,
        request.prepared.cwd.clone(),
        /*plugin_attribution*/ None,
        output_buffer,
        "PRE_DENIAL_MARKER".to_string(),
        "Network access denied".to_string(),
        Duration::from_millis(7),
    )
    .await;

    let event = tokio::time::timeout(Duration::from_secs(1), rx_event.recv())
        .await
        .expect("timed out waiting for failed command execution item")
        .expect("event channel closed");
    let codex_protocol::protocol::EventMsg::ItemCompleted(completed_event) = event.msg else {
        panic!("expected ItemCompleted event");
    };
    let codex_protocol::items::TurnItem::CommandExecution(item) = completed_event.item else {
        panic!("expected CommandExecution item");
    };
    assert_eq!(item.id, "call-unified-denied");
    assert_eq!(
        item.sandbox_type,
        Some(codex_protocol::sandbox::SandboxType::WindowsMxc)
    );
    assert_eq!(
        item.status,
        codex_protocol::items::CommandExecutionStatus::Failed
    );
    assert_eq!(item.exit_code, Some(-1));
    assert_eq!(item.process_id.as_deref(), Some("123"));
    assert_eq!(
        item.aggregated_output.as_deref(),
        Some("PRE_DENIAL_MARKER\nNetwork access denied")
    );
}

#[test]
fn pruning_prefers_exited_processes_outside_recently_used() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), false),
        (2, now - Duration::from_secs(30), true),
        (3, now - Duration::from_secs(20), false),
        (4, now - Duration::from_secs(19), false),
        (5, now - Duration::from_secs(18), false),
        (6, now - Duration::from_secs(17), false),
        (7, now - Duration::from_secs(16), false),
        (8, now - Duration::from_secs(15), false),
        (9, now - Duration::from_secs(14), false),
        (10, now - Duration::from_secs(13), false),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    assert_eq!(candidate, Some(2));
}

#[test]
fn pruning_falls_back_to_lru_when_no_exited() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), false),
        (2, now - Duration::from_secs(30), false),
        (3, now - Duration::from_secs(20), false),
        (4, now - Duration::from_secs(19), false),
        (5, now - Duration::from_secs(18), false),
        (6, now - Duration::from_secs(17), false),
        (7, now - Duration::from_secs(16), false),
        (8, now - Duration::from_secs(15), false),
        (9, now - Duration::from_secs(14), false),
        (10, now - Duration::from_secs(13), false),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    assert_eq!(candidate, Some(1));
}

#[test]
fn pruning_protects_recent_processes_even_if_exited() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), false),
        (2, now - Duration::from_secs(30), false),
        (3, now - Duration::from_secs(20), true),
        (4, now - Duration::from_secs(19), false),
        (5, now - Duration::from_secs(18), false),
        (6, now - Duration::from_secs(17), false),
        (7, now - Duration::from_secs(16), false),
        (8, now - Duration::from_secs(15), false),
        (9, now - Duration::from_secs(14), false),
        (10, now - Duration::from_secs(13), true),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    // (10) is exited but among the last 8; we should drop the LRU outside that set.
    assert_eq!(candidate, Some(1));
}

#[test_case::test_case(false; "running")]
#[test_case::test_case(true; "already_exited")]
#[tokio::test(start_paused = true)]
async fn one_shot_runtime_resumes_before_result_delivery(exited: bool) {
    let process = crate::unified_exec::process_tests::remote_process(
        codex_exec_server::WriteStatus::Accepted,
        None,
    )
    .await;
    let service = crate::elicitation::ElicitationService::new();
    let delivery = service.tool_results.register();
    let prompt = service.command_timeouts.register();
    let timeout = Duration::from_secs(2);
    let mut completion = Completion {
        timeout,
        timed_out: false,
        process: &std::sync::OnceLock::new(),
    };
    let mut collect = Box::pin(UnifiedExecProcessManager::collect_one_shot_output(
        &process,
        &service,
        Instant::now() + timeout,
        &mut completion,
    ));
    assert!(futures::poll!(collect.as_mut()).is_pending());
    tokio::time::advance(timeout * 3).await;
    assert!(futures::poll!(collect.as_mut()).is_pending());
    assert!(!process.timed_out());
    drop(prompt);
    assert!(futures::poll!(collect.as_mut()).is_pending());
    if exited {
        process.terminate_confirmed().await.expect("remote exit");
    }
    tokio::time::advance(timeout).await;
    assert!(futures::poll!(collect.as_mut()).is_pending());
    assert_eq!(process.timed_out(), !exited);
    assert!(process.has_exited());
    drop(delivery);
    let _output = collect.await;
    assert_eq!(completion.timed_out, !exited);
    assert_eq!(process.exit_code(), if exited { None } else { Some(124) });
}

#[test_case::test_case(false; "in_flight")]
#[test_case::test_case(true; "stalled")]
#[tokio::test(start_paused = true)]
#[allow(clippy::await_holding_invalid_type)]
async fn one_shot_timeout_waits_for_in_flight_capture(stalled: bool) {
    let process = crate::unified_exec::process_tests::remote_process(
        codex_exec_server::WriteStatus::Accepted,
        None,
    )
    .await;
    let service = crate::elicitation::ElicitationService::new();
    let delivery = service.tool_results.register();
    let timeout = Duration::from_secs(2);
    let mut completion = Completion {
        timeout,
        timed_out: false,
        process: &std::sync::OnceLock::new(),
    };
    let mut collect = Box::pin(UnifiedExecProcessManager::collect_one_shot_output(
        &process,
        &service,
        Instant::now() + timeout,
        &mut completion,
    ));
    assert!(futures::poll!(collect.as_mut()).is_pending());
    // Simulate the remote reader holding the buffer across a log append.
    let mut capture = process.output_handles().output_buffer.lock().await;
    tokio::time::advance(timeout).await;
    assert!(futures::poll!(collect.as_mut()).is_pending());
    assert!(process.timed_out());
    assert!(!process.cancellation_token().is_cancelled());
    if stalled {
        tokio::time::advance(Duration::from_secs(6)).await;
        assert!(futures::poll!(collect.as_mut()).is_pending());
        assert!(process.cancellation_token().is_cancelled());
    } else {
        capture.push_chunk(ExecOutputStream::Stdout, b"tail");
    }
    drop(capture);
    assert!(futures::poll!(collect.as_mut()).is_pending());
    assert!(process.cancellation_token().is_cancelled());
    drop(delivery);
    let output = collect.await;
    assert_eq!(
        output.to_bytes(),
        if stalled {
            b"".as_slice()
        } else {
            b"tail".as_slice()
        }
    );
    assert!(completion.timed_out);
    assert_eq!(process.exit_code(), Some(124));
}

#[cfg(unix)]
#[tokio::test]
async fn pruning_does_not_evict_live_process_while_exited_process_is_finalizing() {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let exited_process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::Accepted,
            /*terminate_error*/ None,
        )
        .await,
    );
    exited_process
        .terminate_confirmed()
        .await
        .expect("exited process should terminate");
    let live_process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::Accepted,
            /*terminate_error*/ None,
        )
        .await,
    );
    let _interaction_guard = exited_process.interaction_lock().lock_owned().await;
    let now = Instant::now();
    let cwd = PathUri::parse("file:///tmp").expect("test cwd should be valid");
    let mut store = ProcessStore::default();
    let max_process_id =
        i32::try_from(MAX_UNIFIED_EXEC_PROCESSES).expect("process cap should fit in i32");

    for process_id in 1..=max_process_id {
        let is_exited = process_id == 1;
        store.processes.insert(
            process_id,
            ProcessEntry {
                process: if is_exited {
                    Arc::clone(&exited_process)
                } else {
                    Arc::clone(&live_process)
                },
                call_id: format!("call-{process_id}"),
                turn_id: turn.sub_id.clone(),
                process_id,
                cwd: cwd.clone(),
                initial_exec_command_active: Arc::new(AtomicBool::new(false)),
                hook_command: format!("command-{process_id}"),
                tty: false,
                environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
                permissions: super::super::TerminalPermissions::for_launch(
                    turn.initial_environments
                        .primary()
                        .expect("turn environment"),
                    super::super::TerminalSandboxSource::Native,
                    crate::sandboxing::SandboxPermissions::UseDefault,
                    /*additional_permissions*/ None,
                    /*internal_permissions*/ None,
                ),
                session: std::sync::Weak::new(),
                last_used: if is_exited {
                    now - Duration::from_secs(1)
                } else {
                    now
                },
            },
        );
    }

    let pruned = UnifiedExecProcessManager::prune_processes_if_needed(&mut store);

    assert_eq!(
        (pruned.map(|entry| entry.process_id), store.processes.len()),
        (None, MAX_UNIFIED_EXEC_PROCESSES)
    );
}

#[tokio::test(start_paused = true)]
async fn cancelled_stdin_wait_preserves_remote_output() {
    let (session, turn, _events) = crate::session::tests::make_session_and_context_with_rx().await;
    let manager = &session.services.unified_exec_manager;
    let step = crate::session::step_context::StepContext::for_test(Arc::clone(&turn));
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        Arc::clone(&step),
        CancellationToken::new(),
        "write".into(),
    );
    let process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::StdinClosed,
            /*terminate_error*/ None,
        )
        .await,
    );
    let environment = turn
        .initial_environments
        .primary()
        .expect("turn environment");
    let entry = ProcessEntry {
        process: Arc::clone(&process),
        process_id: 1,
        call_id: "launch".into(),
        turn_id: turn.sub_id.clone(),
        cwd: environment.selection.cwd.clone(),
        initial_exec_command_active: Arc::new(AtomicBool::new(false)),
        hook_command: "echo".into(),
        tty: true,
        environment_id: environment.selection.environment_id.clone(),
        permissions: super::super::TerminalPermissions::for_launch(
            environment,
            super::super::TerminalSandboxSource::Native,
            crate::sandboxing::SandboxPermissions::UseDefault,
            None,
            None,
        ),
        session: Arc::downgrade(&session),
        last_used: Instant::now(),
    };
    manager
        .process_store
        .lock()
        .await
        .processes
        .insert(1, entry);
    let terminal = manager.resolve_terminal(1).await.expect("live terminal");
    let lock = process.interaction_lock().lock_owned().await;
    let write = manager.write_stdin(
        &context,
        WriteStdinRequest {
            terminal: &terminal,
            input: "stale",
            max_output_tokens: None,
            truncation_policy: step.settings.model_info.truncation_policy.into(),
            interaction_event: None,
        },
    );
    tokio::pin!(write);
    assert!(futures::poll!(write.as_mut()).is_pending());

    // The turn is cancelled while the callback still has a live invocation token.
    step.turn_cancellation.cancel();
    assert!(!context.cancellation_token.is_cancelled());
    assert!(matches!(
        process.write(b"previous").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    let output = process.output_handles();
    output
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"final output");
    drop(lock);
    assert!(matches!(write.await, Err(UnifiedExecError::Cancelled)));
    assert_eq!(
        output.output_buffer.lock().await.pending.to_bytes(),
        b"final output"
    );
}

#[test_case::test_case(false, false; "dropped_during_details")]
#[test_case::test_case(true, true; "cancelled_before_acceptance")]
#[test_case::test_case(true, false; "accepted")]
#[tokio::test]
#[allow(clippy::await_holding_invalid_type)]
async fn foreground_handoff_requires_a_live_caller(received: bool, cancelled: bool) {
    let process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::Accepted,
            None,
        )
        .await,
    );
    let token = CancellationToken::new();
    let output = process.output_handles();
    let lock = output.output_buffer.lock().await;
    let active = Arc::new(AtomicBool::new(true));
    let guard = InitialExecCommandGuard {
        active: Some(Arc::clone(&active)),
        foreground: Some(Arc::clone(&process)),
        collection_finished: output.collection_finished.clone(),
    };
    let building = Arc::clone(&process);
    let (ready, waiting) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        ready.send(()).expect("caller");
        building
            .result_details(&mut CapturedStream::default(), OutputScope::Batch, None)
            .await;
        guard
    });
    waiting.await.expect("building output");
    if received {
        drop(lock);
        let guard = task.await.expect("foreground result");
        assert!(!process.background.load(Ordering::Acquire));
        if cancelled {
            token.cancel();
            assert!(matches!(
                guard.accept(&token),
                Err(UnifiedExecError::Cancelled)
            ));
        } else {
            guard.accept(&token).expect("accept handoff");
            token.cancel();
        }
    } else {
        drop(task);
        drop(lock);
    }
    tokio::time::timeout(
        Duration::from_secs(2),
        output.collection_finished.cancelled(),
    )
    .await
    .expect("foreground guard released");
    let accepted = received && !cancelled;
    assert!(!active.load(Ordering::Acquire));
    assert_eq!(process.background.load(Ordering::Acquire), accepted);
    assert_eq!(process.cancel_foreground.is_cancelled(), !accepted);
}
