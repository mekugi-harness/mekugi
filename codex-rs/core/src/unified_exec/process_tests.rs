#![cfg(test)]

use super::process::OutputDrainPolicy;
use super::process::UnifiedExecProcess;
use crate::unified_exec::UnifiedExecError;
use codex_exec_server::ExecOutputStream;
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
use codex_protocol::sandbox::SandboxType;
use pretty_assertions::assert_eq;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::sync::watch;

struct MockExecProcess {
    process_id: ProcessId,
    write_response: WriteResponse,
    read_responses: Mutex<VecDeque<ReadResponse>>,
    terminate_error: Option<String>,
    wake_tx: watch::Sender<u64>,
    cleanup: Option<tokio::sync::mpsc::UnboundedSender<&'static str>>,
}

impl MockExecProcess {
    async fn read(&self) -> Result<ReadResponse, ExecServerError> {
        Ok(self
            .read_responses
            .lock()
            .await
            .pop_front()
            .unwrap_or(ReadResponse {
                chunks: Vec::new(),
                next_seq: 1,
                exited: false,
                exit_code: None,
                closed: false,
                failure: None,
                sandbox_denied: false,
            }))
    }

    async fn terminate(&self) -> Result<(), ExecServerError> {
        if let Some(cleanup) = &self.cleanup {
            let _ = cleanup.send("terminate");
        }
        if let Some(message) = &self.terminate_error {
            return Err(ExecServerError::Protocol(message.clone()));
        }
        Ok(())
    }
}

impl ExecProcess for MockExecProcess {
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
        Box::pin(MockExecProcess::read(self))
    }

    fn write(&self, _chunk: Vec<u8>) -> ExecProcessFuture<'_, WriteResponse> {
        Box::pin(async { Ok(self.write_response.clone()) })
    }

    fn signal(&self, _signal: ProcessSignal) -> ExecProcessFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn terminate(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(MockExecProcess::terminate(self))
    }

    fn abandon_start(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(async {
            if let Some(cleanup) = &self.cleanup {
                let _ = cleanup.send("abandon");
            }
            Ok(())
        })
    }
}

pub(super) async fn remote_process(
    write_status: WriteStatus,
    terminate_error: Option<String>,
) -> UnifiedExecProcess {
    UnifiedExecProcess::from_exec_server_started(
        mock_started_process(write_status, terminate_error),
        OutputDrainPolicy::WaitForOutputClosure,
        Default::default(),
    )
    .await
    .expect("remote process should start")
}

fn mock_started_process(
    write_status: WriteStatus,
    terminate_error: Option<String>,
) -> StartedExecProcess {
    tracked_start(write_status, terminate_error, None)
}

fn tracked_start(
    write_status: WriteStatus,
    terminate_error: Option<String>,
    cleanup: Option<tokio::sync::mpsc::UnboundedSender<&'static str>>,
) -> StartedExecProcess {
    let (wake_tx, _wake_rx) = watch::channel(0);
    StartedExecProcess {
        process: Arc::new(MockExecProcess {
            process_id: "test-process".to_string().into(),
            write_response: WriteResponse {
                status: write_status,
            },
            read_responses: Mutex::new(VecDeque::new()),
            terminate_error,
            wake_tx,
            cleanup,
        }),
        sandbox_type: None,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn graceful_cleanup_defers_the_exit_seen_by_shell_evidence() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut spawned = codex_utils_pty::spawn_pipe_process(
        "/bin/sh",
        &[
            "-c".into(),
            "trap 'echo final; exit 7' TERM; echo ready; read line".into(),
        ],
        dir.path(),
        &std::env::vars().collect(),
        &None,
        &[],
    )
    .await?;
    let limit = std::time::Duration::from_secs(5);
    assert_eq!(
        tokio::time::timeout(limit, spawned.stdout_rx.recv()).await?,
        Some(b"ready\n".to_vec())
    );
    let process = Arc::new(
        UnifiedExecProcess::from_spawned(
            spawned,
            super::process::Launch {
                background: true,
                ..Default::default()
            },
        )
        .await?,
    );
    let mut stop = Box::pin(Arc::clone(&process).terminate_gracefully());
    assert!(futures::poll!(&mut stop).is_pending());
    // Hold the stop future between TERM and KILL even after the leader exits.
    tokio::time::timeout(limit, async {
        while !process.has_exited() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    tokio::task::yield_now().await;
    assert!(!process.cancellation_token().is_cancelled());
    tokio::time::timeout(limit, stop).await?;
    assert!(process.cancellation_token().is_cancelled());
    assert_eq!(process.exit_code(), Some(7));
    assert_eq!(
        process
            .output_handles()
            .output_buffer
            .lock()
            .await
            .transcript
            .to_bytes(),
        b"final\n"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn graceful_cleanup_waits_for_late_executor_output_and_status() {
    let process = Arc::new(remote_with_retained_output(WriteStatus::StdinClosed).await);
    // A closed writer reports exit before the retained transcript has replayed.
    process.output_handles().collection_finished.cancel();
    assert!(process.write(b"hello").await.is_err());
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(process.exit_code(), None);
    let mut stop = Box::pin(Arc::clone(&process).terminate_gracefully());
    assert!(futures::poll!(&mut stop).is_pending());
    stop.await;
    assert_eq!(process.exit_code(), Some(7));
    assert_eq!(
        process
            .output_handles()
            .output_buffer
            .lock()
            .await
            .transcript
            .to_bytes(),
        b"cleanup output"
    );
}

#[tokio::test(start_paused = true)]
async fn graceful_cleanup_bounds_a_silent_executor() {
    let process = Arc::new(remote_process(WriteStatus::Accepted, None).await);
    tokio::time::timeout(
        std::time::Duration::from_secs(6),
        Arc::clone(&process).terminate_gracefully(),
    )
    .await
    .expect("cleanup must not hang without a final event");
    assert!(process.has_exited());
    assert!(process.failure_message().is_some());
}

#[tokio::test]
async fn remote_write_unknown_process_marks_process_exited() {
    let process = remote_process(WriteStatus::UnknownProcess, /*terminate_error*/ None).await;

    let err = process
        .write(b"hello")
        .await
        .expect_err("expected write failure");

    assert!(matches!(err, UnifiedExecError::WriteToStdin));
    assert!(process.has_exited());
}

#[tokio::test]
async fn remote_write_closed_stdin_marks_process_exited() {
    let process = remote_process(WriteStatus::StdinClosed, /*terminate_error*/ None).await;

    let err = process
        .write(b"hello")
        .await
        .expect_err("expected write failure");

    assert!(matches!(err, UnifiedExecError::WriteToStdin));
    assert!(process.has_exited());
}

#[tokio::test]
async fn fail_and_terminate_preserves_failure_message() {
    let process = remote_process(WriteStatus::StdinClosed, /*terminate_error*/ None).await;

    process.fail_and_terminate("network denied".to_string());
    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");
    process.fail_and_terminate("second failure".to_string());

    assert_eq!(
        (
            process.has_exited(),
            process.exit_code(),
            process.failure_message()
        ),
        (true, None, Some("network denied".to_string()))
    );
}

async fn remote_with_retained_output(write_status: WriteStatus) -> UnifiedExecProcess {
    let (wake_tx, _wake_rx) = watch::channel(0);
    UnifiedExecProcess::from_exec_server_started(
        StartedExecProcess {
            process: Arc::new(MockExecProcess {
                process_id: "test-process".to_string().into(),
                write_response: WriteResponse {
                    status: write_status,
                },
                read_responses: Mutex::new(VecDeque::from([ReadResponse {
                    chunks: vec![codex_exec_server::ProcessOutputChunk {
                        seq: 1,
                        stream: ExecOutputStream::Stdout,
                        chunk: b"cleanup output".to_vec().into(),
                    }],
                    next_seq: 2,
                    exited: true,
                    exit_code: Some(7),
                    closed: true,
                    failure: None,
                    sandbox_denied: true,
                }])),
                terminate_error: None,
                wake_tx,
                cleanup: None,
            }),
            sandbox_type: None,
        },
        OutputDrainPolicy::WaitForOutputClosure,
        Default::default(),
    )
    .await
    .expect("remote process should start")
}

#[test_case::test_case(WriteStatus::UnknownProcess; "unknown_process")]
#[test_case::test_case(WriteStatus::StdinClosed; "closed_stdin")]
#[tokio::test(start_paused = true)]
async fn remote_lifecycle_updates_preserve_recovered_exit_state(write_status: WriteStatus) {
    let process = remote_with_retained_output(write_status).await;
    // A rejected write first reports exit without a status. The final read then
    // recovers the executor's actual exit code and sandbox-denial classification.
    process.output_handles().collection_finished.cancel();
    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process.output_handles().output_closed.cancelled().await;

    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process.fail_and_terminate("network denied".to_string());
    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");

    assert_eq!(
        (
            process.has_exited(),
            process.exit_code(),
            process.failure_message()
        ),
        (true, Some(7), Some("network denied".to_string()))
    );
    assert!(matches!(
        process.check_for_sandbox_denial().await,
        Err(UnifiedExecError::SandboxDenied { .. })
    ));
}

#[tokio::test]
async fn remote_terminate_confirmed_updates_state_on_success_only() {
    let process = remote_process(
        WriteStatus::Accepted,
        Some("terminate unavailable".to_string()),
    )
    .await;

    let err = process
        .terminate_confirmed()
        .await
        .expect_err("expected terminate failure");

    assert!(matches!(err, UnifiedExecError::ProcessFailed { .. }));
    assert!(!process.has_exited());

    let process = remote_process(WriteStatus::Accepted, /*terminate_error*/ None).await;

    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");

    assert!(process.has_exited());
}

#[tokio::test]
async fn remote_process_normalizes_reported_sandbox_type_for_host_execution() {
    for (reported, expected) in [
        (serde_json::Value::Null, None),
        (serde_json::json!("none"), Some(SandboxType::None)),
        (serde_json::json!("linuxSeccomp"), Some(SandboxType::None)),
    ] {
        let mut started =
            mock_started_process(WriteStatus::Accepted, /*terminate_error*/ None);
        started.sandbox_type = serde_json::from_value(reported).expect("valid executor metadata");
        let process = UnifiedExecProcess::from_exec_server_started(
            started,
            OutputDrainPolicy::WaitForOutputClosure,
            Default::default(),
        )
        .await
        .expect("remote process should start");
        assert_eq!(process.sandbox_type(), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn failed_log_still_returns_a_bounded_tail_and_counts() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let process = remote_process(WriteStatus::Accepted, None).await;
    // The one MiB buffer drops the first byte of the first orange at
    // its midpoint. Both the maximum and one-token tails split a character.
    let suffix = format!("{}🍊x", "a".repeat(524_280));
    let original = format!("{}🍊{suffix}", "a".repeat(524_288));
    {
        let mut buffers = process.output_handles().output_buffer.lock().await;
        buffers.log = super::command_log::CommandLog::new(Some(dir.path().join("missing")));
        buffers.push_chunk(ExecOutputStream::Stdout, original.as_bytes());
    }
    process.terminate_confirmed().await?;
    let terminal = super::TerminalSession {
        process_id: 17,
        process: Arc::new(process),
        call_id: "missing-log".into(),
        hook_command: "noisy".into(),
        tool_cwd: None,
        environment_id: "test".into(),
    };
    terminal.completion_for_review().await;
    let small = terminal.completed_result(/*budget*/ 1).unwrap();
    assert!(
        small.raw_output.text.capacity() <= 4,
        "one-token read copied {} bytes",
        small.raw_output.text.capacity()
    );
    let result = small.command_value();
    assert!(result["log_error"].is_string());
    assert!(result.get("log_path").is_none());
    assert_eq!(result["output"], "x");
    assert_eq!(result["truncated"], true);
    assert_eq!(result["original_token_count"], 262_145);
    assert_eq!(result["returned_token_count"], 1);
    let reread = terminal
        .completed_result(/*budget*/ 500_000)
        .unwrap()
        .command_value();
    assert_eq!(reread["output"].as_str(), Some(suffix.as_str()));
    assert_eq!(reread["truncated"], true);
    assert_eq!(reread["original_token_count"], 262_145);
    assert_eq!(reread["returned_token_count"], 131_072);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn closed_output_is_classified_without_waiting_for_more_output() {
    let process = remote_process(WriteStatus::Accepted, /*terminate_error*/ None).await;
    let output = process.output_handles();
    output
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stderr, b"permission denied");
    process.terminate_confirmed().await.expect("terminate");
    output.output_closed.cancelled().await;

    let start = tokio::time::Instant::now();
    process
        .check_for_sandbox_denial()
        .await
        .expect("stderr alone is not an executor-reported sandbox denial");
    assert_eq!(start.elapsed(), std::time::Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn output_closing_during_denial_check_wakes_without_timeout() {
    let process = remote_process(WriteStatus::Accepted, /*terminate_error*/ None).await;
    process
        .output_handles()
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stderr, b"permission denied");

    let check = process.check_for_sandbox_denial();
    tokio::pin!(check);
    let start = tokio::time::Instant::now();
    assert!(futures::poll!(check.as_mut()).is_pending());
    process.terminate_confirmed().await.expect("terminate");

    check
        .await
        .expect("stderr alone is not an executor-reported sandbox denial");
    assert_eq!(start.elapsed(), std::time::Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn open_output_preserves_denial_context_timeout() {
    let process = remote_process(WriteStatus::Accepted, /*terminate_error*/ None).await;

    let start = tokio::time::Instant::now();
    process
        .check_for_sandbox_denial()
        .await
        .expect("running process is not a sandbox denial");
    assert_eq!(start.elapsed(), std::time::Duration::from_millis(20));
}

#[test_case::test_case(false, "abandon"; "cancel_during_grace")]
#[test_case::test_case(true, "terminate"; "managed_after_grace")]
#[tokio::test(start_paused = true)]
async fn remote_startup_cleanup_runs_once(managed: bool, expected: &str) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut launch = Box::pin(UnifiedExecProcess::from_exec_server_started(
        tracked_start(WriteStatus::Accepted, None, Some(tx)),
        OutputDrainPolicy::WaitForOutputClosure,
        Default::default(),
    ));
    assert!(futures::poll!(launch.as_mut()).is_pending());
    if managed {
        let mut process = launch.await.expect("remote process should start");
        process.mark_managed();
        drop(process);
    } else {
        drop(launch);
    }
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        assert_eq!(rx.recv().await, Some(expected));
        assert_eq!(rx.recv().await, None);
    })
    .await
    .expect("cleanup must finish and release the process");
}
