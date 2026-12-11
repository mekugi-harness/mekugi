use anyhow::Context;
use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use codex_config::test_support::CloudConfigBundleFixture;
use codex_core::TurnInputRequest;
use codex_features::Feature;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::ResponseItem;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSandboxPolicyContext;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_protocol::permissions::project_roots_glob_pattern;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::EnvironmentConfigState;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::protocol::TurnEnvironmentRequest;
use codex_protocol::protocol::TurnEnvironmentRequests;
use codex_protocol::user_input::UserInput;
use codex_utils_path_uri::PathUri;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::startup::STARTUP_TIMEOUT;
use core_test_support::startup::expect_startup;
use core_test_support::test_codex::test_codex;
use core_test_support::test_codex::turn_permission_fields;
use futures::SinkExt;
use futures::StreamExt;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use test_case::test_case;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

const CALL_ID: &str = "pushed-remote-process-events";
const POLL_CALL_ID: &str = "poll-remote-process-events";
const DRAIN_POLL_CALL_ID: &str = "poll-during-remote-drain";
const COMPLETE_OUTPUT: &str = "pushed remote output\n";
const RECOVERED_OUTPUT: &str = "recovered missing output\n";
const RETAINED_OUTPUT: &str = "retained output\n";
const REPLAY_OUTPUT_EVENT_COUNT: u64 = 1024;
const REPLAY_RETAINED_OUTPUT_SEQ: u64 = 800;

#[derive(Debug, Clone, Copy)]
#[cfg_attr(windows, allow(dead_code))]
enum PushedExecScenario {
    Complete,
    OutputAfterExit,
    OutputAfterRecoveredExit,
    OutputOpenAtDeadline,
    OutputOpenAtFinalPoll,
    OutputOpenWhenCancelled,
    OutputOpenWhenResumableCancelled,
    OutputOpenWhenTerminated,
    OutputOpenWhenTerminatedBeforeYield,
    CodexPath,
    CodexPathDefaultFeature,
    CodexPathDisabledFeature,
    CodexPathWithExplicitOverride,
    UnusableCodexPath,
    DirectDenied { output_closed: bool },
    DenyOldLinux,
    DenyOldLinuxWithWritableRoot,
    RejectedLongWindowsDangerousCommand,
    LegacyExit,
    ReplayGap,
}

#[derive(Debug)]
struct PushedExecServerResult {
    process_read_requests: usize,
    process_start: Value,
}

async fn read_exec_server_json(
    websocket: &mut WebSocketStream<TcpStream>,
    wait: Duration,
) -> Value {
    loop {
        match timeout(wait, websocket.next())
            .await
            .expect("websocket read should not time out")
            .expect("websocket should stay open")
            .expect("websocket frame should read")
        {
            Message::Text(text) => {
                return serde_json::from_str(text.as_ref()).expect("valid JSON-RPC message");
            }
            Message::Binary(bytes) => {
                return serde_json::from_slice(bytes.as_ref()).expect("valid JSON-RPC message");
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("expected JSON-RPC message, got {other:?}"),
        }
    }
}

async fn send_exec_server_json(websocket: &mut WebSocketStream<TcpStream>, message: Value) {
    websocket
        .send(Message::Text(message.to_string().into()))
        .await
        .expect("exec-server message should send");
}

async fn accept_initialized_exec_server(listener: TcpListener) -> WebSocketStream<TcpStream> {
    let (stream, _) = listener.accept().await.expect("connection");
    let mut websocket = accept_async(stream).await.expect("websocket handshake");

    let initialize = read_exec_server_json(&mut websocket, Duration::from_secs(/*secs*/ 5)).await;
    assert_eq!(initialize["method"], "initialize");
    send_exec_server_json(
        &mut websocket,
        json!({
            "id": initialize["id"],
            "result": { "sessionId": "test-session" }
        }),
    )
    .await;
    let initialized = read_exec_server_json(&mut websocket, Duration::from_secs(/*secs*/ 5)).await;
    assert_eq!(initialized["method"], "initialized");

    websocket
}

async fn send_environment_info(
    websocket: &mut WebSocketStream<TcpStream>,
    scenario: PushedExecScenario,
) {
    let info = read_exec_server_json(websocket, STARTUP_TIMEOUT).await;
    assert_eq!(info["method"], "environment/info");
    respond_environment_info(websocket, &info["id"], scenario).await;
}

async fn respond_environment_info(
    websocket: &mut WebSocketStream<TcpStream>,
    id: &Value,
    scenario: PushedExecScenario,
) {
    let shell = if matches!(
        scenario,
        PushedExecScenario::RejectedLongWindowsDangerousCommand
    ) {
        json!({ "name": "powershell", "path": "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe" })
    } else {
        json!({ "name": "zsh", "path": "/bin/zsh" })
    };
    let platform_os = match scenario {
        PushedExecScenario::RejectedLongWindowsDangerousCommand => Some("windows"),
        PushedExecScenario::DenyOldLinux | PushedExecScenario::DenyOldLinuxWithWritableRoot => {
            Some("linux")
        }
        _ => None,
    };
    let mut capabilities = json!({});
    if matches!(scenario, PushedExecScenario::DenyOldLinuxWithWritableRoot) {
        capabilities["linuxRootWritePreservesDevices"] = json!(true);
    }
    let mut response = json!({
        "id": id,
        "result": {
            "shell": shell,
            "platformOs": platform_os,
            "capabilities": capabilities,
        }
    });
    if matches!(
        scenario,
        PushedExecScenario::CodexPath
            | PushedExecScenario::CodexPathDefaultFeature
            | PushedExecScenario::CodexPathDisabledFeature
            | PushedExecScenario::CodexPathWithExplicitOverride
    ) {
        response["result"]["prependPathDirs"] = json!([
            "file:///executor/codex-path",
            "file:///executor/extra-tools",
        ]);
    } else if matches!(scenario, PushedExecScenario::UnusableCodexPath) {
        response["result"]["prependPathDirs"] = json!(["file:///executor/codex%3Apath"]);
    }
    send_exec_server_json(websocket, response).await;
}

async fn serve_exec_with_pushed_events(
    listener: TcpListener,
    scenario: PushedExecScenario,
    process_started: Arc<AtomicBool>,
    output_ready: Arc<tokio::sync::Notify>,
    drain_read_ready: Arc<tokio::sync::Notify>,
) -> PushedExecServerResult {
    let mut websocket = accept_initialized_exec_server(listener).await;
    send_environment_info(&mut websocket, scenario).await;

    let process_start = loop {
        // The runtime may still be finishing local setup before its first tool call.
        let request = read_exec_server_json(&mut websocket, STARTUP_TIMEOUT).await;
        match request["method"].as_str() {
            Some("process/start") => {
                process_started.store(true, Ordering::SeqCst);
                break request;
            }
            Some("environment/info") => {
                respond_environment_info(&mut websocket, &request["id"], scenario).await;
            }
            Some("fs/getMetadata") => {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": request["id"],
                        "error": { "code": -32004, "message": "not found" }
                    }),
                )
                .await;
            }
            Some("fs/canonicalize") => {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": request["id"],
                        "result": { "path": request["params"]["path"] }
                    }),
                )
                .await;
            }
            Some("fs/walk") => {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": request["id"],
                        "result": { "entries": [], "errors": [], "truncated": false }
                    }),
                )
                .await;
            }
            method => panic!("unexpected exec-server request before process/start: {method:?}"),
        }
    };
    let process_id = process_start["params"]["processId"]
        .as_str()
        .expect("process/start should include processId")
        .to_string();

    let replay_output = |seq| -> &'static [u8] {
        match seq {
            1 => RECOVERED_OUTPUT.as_bytes(),
            REPLAY_RETAINED_OUTPUT_SEQ => RETAINED_OUTPUT.as_bytes(),
            _ => b"x",
        }
    };
    let replay_stream = |seq| if seq == 1 { "stderr" } else { "stdout" };
    if matches!(scenario, PushedExecScenario::ReplayGap) {
        // The process replay log retains 256 events. This burst is much larger
        // than both that log and the JSON-RPC event queue, so the reader must
        // apply enough notifications to evict seq 1 before it can read the
        // start response. The total output stays well below the server's 1 MiB
        // retained-output limit, making the subsequent read genuinely able to
        // recover every missing chunk.
        for seq in 1..=REPLAY_OUTPUT_EVENT_COUNT {
            send_exec_server_json(
                &mut websocket,
                json!({
                    "method": "process/output",
                    "params": {
                        "processId": &process_id,
                        "seq": seq,
                        "stream": replay_stream(seq),
                        "chunk": BASE64_STANDARD.encode(replay_output(seq)),
                    }
                }),
            )
            .await;
        }
        send_exec_server_json(
            &mut websocket,
            json!({
                "method": "process/exited",
                "params": {
                    "processId": &process_id,
                    "seq": REPLAY_OUTPUT_EVENT_COUNT + 1,
                    "exitCode": 0,
                    "sandboxDenied": false,
                }
            }),
        )
        .await;
    }

    send_exec_server_json(
        &mut websocket,
        json!({
            "id": process_start["id"],
            "result": { "processId": &process_id }
        }),
    )
    .await;

    let output_stays_open = matches!(
        scenario,
        PushedExecScenario::OutputOpenAtDeadline
            | PushedExecScenario::OutputOpenAtFinalPoll
            | PushedExecScenario::OutputOpenWhenCancelled
            | PushedExecScenario::OutputOpenWhenResumableCancelled
            | PushedExecScenario::OutputOpenWhenTerminated
            | PushedExecScenario::OutputOpenWhenTerminatedBeforeYield
    );
    if output_stays_open || matches!(scenario, PushedExecScenario::OutputAfterExit) {
        output_ready.notified().await;
    }
    let mut process_read_requests = 0;
    match scenario {
        PushedExecScenario::OutputAfterExit
        | PushedExecScenario::OutputAfterRecoveredExit
        | PushedExecScenario::OutputOpenAtDeadline
        | PushedExecScenario::OutputOpenAtFinalPoll
        | PushedExecScenario::OutputOpenWhenCancelled
        | PushedExecScenario::OutputOpenWhenResumableCancelled
        | PushedExecScenario::OutputOpenWhenTerminated
        | PushedExecScenario::OutputOpenWhenTerminatedBeforeYield => {
            send_exec_server_json(
                &mut websocket,
                json!({
                    "method": "process/output",
                    "params": {
                        "processId": &process_id,
                        "seq": 1,
                        "stream": "stdout",
                        "chunk": BASE64_STANDARD.encode("pushed "),
                    }
                }),
            )
            .await;
            let mut exit = json!({
                "method": "process/exited",
                "params": {
                    "processId": &process_id,
                    "seq": 2,
                    "exitCode": 0,
                }
            });
            if !matches!(scenario, PushedExecScenario::OutputAfterRecoveredExit) {
                exit["params"]["sandboxDenied"] = json!(false);
            }
            send_exec_server_json(&mut websocket, exit).await;
            if matches!(scenario, PushedExecScenario::OutputAfterRecoveredExit) {
                let read = read_exec_server_json(&mut websocket, STARTUP_TIMEOUT).await;
                assert_eq!(read["method"], "process/read");
                process_read_requests += 1;
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": read["id"],
                        "result": {
                            "chunks": [],
                            "nextSeq": 3,
                            "exited": true,
                            "exitCode": 0,
                            "closed": false,
                            "failure": null,
                            "sandboxDenied": false,
                        }
                    }),
                )
                .await;
            }
            if matches!(scenario, PushedExecScenario::OutputAfterExit) {
                // Keep the tail in transit until the initial collection yields.
                output_ready.notified().await;
            }
            // Model foreground output delayed in transit beyond the local post-exit grace.
            // An active final poll must also outlive the five-second background drain.
            tokio::time::sleep(
                if matches!(scenario, PushedExecScenario::OutputOpenAtFinalPoll) {
                    Duration::from_secs(6)
                } else {
                    Duration::from_millis(250)
                },
            )
            .await;
            if !matches!(scenario, PushedExecScenario::OutputOpenAtDeadline) {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "method": "process/output",
                        "params": {
                            "processId": &process_id,
                            "seq": 3,
                            "stream": "stdout",
                            "chunk": BASE64_STANDARD.encode("remote output\n"),
                        }
                    }),
                )
                .await;
            }
            if !output_stays_open || matches!(scenario, PushedExecScenario::OutputOpenAtFinalPoll) {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "method": "process/closed",
                        "params": { "processId": &process_id, "seq": 4 }
                    }),
                )
                .await;
            }
        }
        PushedExecScenario::Complete
        | PushedExecScenario::DenyOldLinux
        | PushedExecScenario::DenyOldLinuxWithWritableRoot
        | PushedExecScenario::CodexPath
        | PushedExecScenario::CodexPathDefaultFeature
        | PushedExecScenario::CodexPathDisabledFeature
        | PushedExecScenario::CodexPathWithExplicitOverride
        | PushedExecScenario::UnusableCodexPath => {
            let encoded_output = BASE64_STANDARD.encode(COMPLETE_OUTPUT);
            for message in [
                json!({
                    "method": "process/output",
                    "params": {
                        "processId": &process_id,
                        "seq": 1,
                        "stream": "stdout",
                        "chunk": encoded_output,
                    }
                }),
                json!({
                    "method": "process/exited",
                    "params": {
                        "processId": &process_id,
                        "seq": 2,
                        "exitCode": 0,
                        "sandboxDenied": false,
                    }
                }),
                json!({
                    "method": "process/closed",
                    "params": { "processId": &process_id, "seq": 3 }
                }),
            ] {
                send_exec_server_json(&mut websocket, message).await;
            }
        }
        PushedExecScenario::RejectedLongWindowsDangerousCommand => {
            panic!("dangerous command must not reach the executor")
        }
        PushedExecScenario::DirectDenied { output_closed } => {
            send_exec_server_json(
                &mut websocket,
                json!({
                    "method": "process/exited",
                    "params": {
                        "processId": &process_id,
                        "seq": 1,
                        "exitCode": 1,
                        "sandboxDenied": true,
                    }
                }),
            )
            .await;
            if output_closed {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "method": "process/closed",
                        "params": { "processId": &process_id, "seq": 2 }
                    }),
                )
                .await;
            }
        }
        PushedExecScenario::LegacyExit => {
            send_exec_server_json(
                &mut websocket,
                json!({
                    "method": "process/exited",
                    "params": {
                        "processId": &process_id,
                        "seq": 1,
                        "exitCode": 1,
                    }
                }),
            )
            .await;
        }
        PushedExecScenario::ReplayGap => {}
    }

    let mut pending_drain_response = None;
    loop {
        let wait = if output_stays_open {
            STARTUP_TIMEOUT
        } else {
            Duration::from_secs(/*secs*/ 5)
        };
        let request = tokio::select! {
            request = read_exec_server_json(&mut websocket, wait) => request,
            _ = output_ready.notified(), if pending_drain_response.is_some() => {
                send_exec_server_json(
                    &mut websocket,
                    pending_drain_response.take().expect("pending final read"),
                ).await;
                continue;
            }
        };
        match request["method"].as_str() {
            Some("fs/getMetadata") => {
                // Starting the polling turn still needs filesystem metadata while the read waits.
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": request["id"],
                        "error": { "code": -32004, "message": "not found" }
                    }),
                )
                .await;
            }
            Some("process/read") => {
                process_read_requests += 1;
                let result = match scenario {
                    PushedExecScenario::OutputOpenAtDeadline => {
                        assert_eq!(request["params"]["afterSeq"], 2);
                        // Hold the final read until a later poll yields its buffered output.
                        // The tail remains recoverable even after that poll's deadline.
                        drain_read_ready.notify_one();
                        json!({
                            "chunks": [{
                                "seq": 3,
                                "stream": "stdout",
                                "chunk": BASE64_STANDARD.encode("remote output\n"),
                            }],
                            "nextSeq": 4,
                            "exited": true,
                            "exitCode": 0,
                            "closed": false,
                            "failure": null,
                            "sandboxDenied": false,
                        })
                    }
                    PushedExecScenario::OutputOpenWhenResumableCancelled => json!({
                        "chunks": [],
                        "nextSeq": 4,
                        "exited": true,
                        "exitCode": 0,
                        "closed": false,
                        "failure": null,
                        "sandboxDenied": false,
                    }),
                    PushedExecScenario::OutputAfterExit
                    | PushedExecScenario::OutputAfterRecoveredExit
                    | PushedExecScenario::OutputOpenAtFinalPoll
                    | PushedExecScenario::OutputOpenWhenCancelled
                    | PushedExecScenario::OutputOpenWhenTerminated
                    | PushedExecScenario::OutputOpenWhenTerminatedBeforeYield => {
                        panic!("unexpected read after the delayed-output sequence")
                    }
                    PushedExecScenario::Complete
                    | PushedExecScenario::CodexPath
                    | PushedExecScenario::CodexPathDefaultFeature
                    | PushedExecScenario::CodexPathDisabledFeature
                    | PushedExecScenario::CodexPathWithExplicitOverride
                    | PushedExecScenario::UnusableCodexPath => json!({
                        "chunks": [{
                            "seq": 1,
                            "stream": "stdout",
                            "chunk": BASE64_STANDARD.encode(COMPLETE_OUTPUT),
                        }],
                        "nextSeq": 4,
                        "exited": true,
                        "exitCode": 0,
                        "closed": true,
                        "failure": null,
                        "sandboxDenied": false,
                    }),
                    PushedExecScenario::DirectDenied { output_closed } => json!({
                        "chunks": [],
                        "nextSeq": if output_closed { 3 } else { 2 },
                        "exited": true,
                        "exitCode": 1,
                        "closed": output_closed,
                        "failure": null,
                        "sandboxDenied": true,
                    }),
                    PushedExecScenario::DenyOldLinux
                    | PushedExecScenario::DenyOldLinuxWithWritableRoot => {
                        panic!("unsupported restrictions must not start a remote process")
                    }
                    PushedExecScenario::RejectedLongWindowsDangerousCommand => {
                        panic!("dangerous command must not read a remote process")
                    }
                    PushedExecScenario::LegacyExit => json!({
                        "chunks": [],
                        "nextSeq": 3,
                        "exited": true,
                        "exitCode": 1,
                        "closed": true,
                        "failure": null,
                        "sandboxDenied": true,
                    }),
                    PushedExecScenario::ReplayGap => {
                        let chunks = (1..=REPLAY_OUTPUT_EVENT_COUNT)
                            .map(|seq| {
                                json!({
                                    "seq": seq,
                                    "stream": replay_stream(seq),
                                    "chunk": BASE64_STANDARD.encode(replay_output(seq)),
                                })
                            })
                            .collect::<Vec<_>>();
                        json!({
                            "chunks": chunks,
                            "nextSeq": REPLAY_OUTPUT_EVENT_COUNT + 2,
                            "exited": true,
                            "exitCode": 0,
                            "closed": false,
                            "failure": null,
                            "sandboxDenied": false,
                        })
                    }
                };
                let response = json!({ "id": request["id"], "result": result });
                if matches!(scenario, PushedExecScenario::OutputOpenAtDeadline) {
                    pending_drain_response = Some(response);
                } else {
                    send_exec_server_json(&mut websocket, response).await;
                }
                if matches!(scenario, PushedExecScenario::ReplayGap) && process_read_requests == 1 {
                    send_exec_server_json(
                        &mut websocket,
                        json!({
                            "method": "process/closed",
                            "params": {
                                "processId": &process_id,
                                "seq": REPLAY_OUTPUT_EVENT_COUNT + 2,
                            }
                        }),
                    )
                    .await;
                }
            }
            Some("process/terminate") => {
                send_exec_server_json(
                    &mut websocket,
                    json!({
                        "id": request["id"],
                        "result": { "running": false }
                    }),
                )
                .await;
                return PushedExecServerResult {
                    process_read_requests,
                    process_start,
                };
            }
            method => panic!("unexpected exec-server request: {method:?}"),
        }
    }
}

#[test_case(PushedExecScenario::Complete, false ; "complete_event_stream")]
#[test_case(PushedExecScenario::OutputAfterExit, false ; "output_after_exit")]
#[test_case(PushedExecScenario::OutputAfterRecoveredExit, false ; "output_after_recovered_exit")]
#[test_case(PushedExecScenario::OutputOpenAtDeadline, /*foreign_cwd*/ false ; "output_open_at_deadline")]
#[test_case(PushedExecScenario::OutputOpenAtFinalPoll, /*foreign_cwd*/ false ; "output_open_at_final_poll")]
#[test_case(PushedExecScenario::OutputOpenWhenCancelled, /*foreign_cwd*/ false ; "output_open_when_cancelled")]
#[test_case(PushedExecScenario::OutputOpenWhenResumableCancelled, /*foreign_cwd*/ false ; "output_open_when_resumable_cancelled")]
#[test_case(PushedExecScenario::OutputOpenWhenTerminated, /*foreign_cwd*/ false ; "output_open_when_terminated")]
#[test_case(PushedExecScenario::OutputOpenWhenTerminatedBeforeYield, /*foreign_cwd*/ false ; "output_open_when_terminated_before_yield")]
#[test_case(PushedExecScenario::CodexPath, false ; "codex_path_is_exported_before_nested_command")]
#[test_case(PushedExecScenario::CodexPathDefaultFeature, false ; "codex_path_is_not_exported_by_default")]
#[test_case(PushedExecScenario::CodexPathDisabledFeature, false ; "disabled_codex_path_preserves_original_login_command")]
#[test_case(PushedExecScenario::CodexPathWithExplicitOverride, false ; "explicit_path_override_preserves_original_login_command")]
#[test_case(PushedExecScenario::UnusableCodexPath, false ; "unusable_codex_path_preserves_requested_login_shell")]
#[test_case(PushedExecScenario::DirectDenied { output_closed: false }, false ; "direct_sandbox_denial")]
#[test_case(PushedExecScenario::DirectDenied { output_closed: true }, false ; "direct_sandbox_denial_with_closed_output")]
#[test_case(PushedExecScenario::LegacyExit, false ; "legacy_exit_metadata")]
#[test_case(PushedExecScenario::ReplayGap, false ; "truncated_event_replay")]
#[cfg_attr(not(windows), test_case(PushedExecScenario::Complete, true ; "foreign_windows_working_directory"))]
#[cfg_attr(not(windows), test_case(PushedExecScenario::DenyOldLinux, false ; "old_linux_deny_read_rejects_approved_escalation"))]
#[cfg_attr(not(windows), test_case(PushedExecScenario::DenyOldLinuxWithWritableRoot, false ; "device_only_linux_deny_read_rejects_unchanged_writable_root_metadata"))]
#[cfg_attr(not(windows), test_case(PushedExecScenario::RejectedLongWindowsDangerousCommand, true ; "remote_windows_dangerous_command_rejection_is_bounded"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_command_consumes_pushed_remote_process_events(
    scenario: PushedExecScenario,
    foreign_cwd: bool,
) -> Result<()> {
    let finish_at_deadline = matches!(scenario, PushedExecScenario::OutputOpenAtDeadline);
    let finish_at_final_poll = matches!(scenario, PushedExecScenario::OutputOpenAtFinalPoll);
    let resumable_cancel = matches!(
        scenario,
        PushedExecScenario::OutputOpenWhenResumableCancelled
    );
    let cancel_after_exit =
        resumable_cancel || matches!(scenario, PushedExecScenario::OutputOpenWhenCancelled);
    let output_after_yield = matches!(scenario, PushedExecScenario::OutputAfterExit);
    let terminate_initial_collection = matches!(
        scenario,
        PushedExecScenario::OutputOpenWhenTerminatedBeforeYield
    );
    let terminate_after_exit = terminate_initial_collection
        || matches!(scenario, PushedExecScenario::OutputOpenWhenTerminated);
    let explicit_path = "/user/configured/bin:/user/other/bin";
    let deny_read = matches!(
        scenario,
        PushedExecScenario::DenyOldLinux | PushedExecScenario::DenyOldLinuxWithWritableRoot
    );
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let server = start_mock_server().await;
    let tool_call = match scenario {
        PushedExecScenario::OutputOpenWhenCancelled => ev_function_call(
            CALL_ID, "exec_command", &json!({ "cmd": "pwd", "timeout_ms": 30_000 }).to_string(),
        ),
        _ if deny_read => ev_function_call(
            CALL_ID,
            "exec_command",
            &json!({
                "cmd": "codex-deny-read-escalation-test",
                "sandbox_permissions": "require_escalated",
                "justification": "Can I run outside the workspace?",
            })
            .to_string(),
        ),
        PushedExecScenario::CodexPathWithExplicitOverride | PushedExecScenario::UnusableCodexPath => ev_function_call(
            CALL_ID,
            "exec_command",
            &json!({
                "cmd": "sh -c 'command -v rg'",
                "login": true,
                "yield_time_ms": 1_000,
            })
            .to_string(),
        ),
        _ => ev_function_call(
            CALL_ID,
            "exec_command",
            &json!({
                "cmd": match scenario {
                    PushedExecScenario::RejectedLongWindowsDangerousCommand => format!(
                        "Remove-Item test -Force; {}",
                        "Write-Output filler; ".repeat(2_000)
                    ),
                    PushedExecScenario::CodexPath
                    | PushedExecScenario::CodexPathDefaultFeature
                    | PushedExecScenario::CodexPathDisabledFeature => "sh -c 'command -v rg'".to_string(),
                    _ => "pwd".to_string(),
                },
                "tty": output_after_yield,
                "yield_time_ms": if resumable_cancel || terminate_initial_collection { 30_000 } else { 1_000 },
            })
            .to_string(),
        ),
    };
    let mut responses = vec![
        sse(vec![
            ev_response_created("resp-1"),
            tool_call,
            ev_completed("resp-1"),
        ]),
        sse(vec![
            ev_response_created("resp-2"),
            ev_assistant_message("msg-2", "done"),
            ev_completed("resp-2"),
        ]),
    ];
    if cancel_after_exit {
        responses.truncate(/*len*/ 1);
    }
    if output_after_yield || finish_at_final_poll {
        responses.insert(
            /*index*/ 1,
            sse(vec![
                ev_response_created("resp-poll"),
                ev_function_call(
                    POLL_CALL_ID,
                    "write_stdin",
                    &json!({
                        "session_id": 1000,
                        // Exit is already observed; skip stdin but still collect the tail.
                        "chars": if output_after_yield { "ignored\n" } else { "" },
                        // The final poll receives output after the five-second background drain.
                        "yield_time_ms": if finish_at_final_poll { 10_000 } else { 1_000 },
                    })
                    .to_string(),
                ),
                ev_completed("resp-poll"),
            ]),
        );
    }
    if finish_at_deadline {
        for call_id in [DRAIN_POLL_CALL_ID, POLL_CALL_ID] {
            responses.push(sse(vec![
                ev_response_created(call_id),
                ev_function_call(
                    call_id,
                    "write_stdin",
                    &json!({ "session_id": 1000, "chars": "", "yield_time_ms": 1_000 }).to_string(),
                ),
                ev_completed(call_id),
            ]));
        }
        responses.push(sse(vec![
            ev_response_created("resp-drained"),
            ev_assistant_message("msg-drained", "done"),
            ev_completed("resp-drained"),
        ]));
    }
    let response_mock = mount_sse_sequence(&server, responses).await;
    let exec_server_url = format!("ws://{}", listener.local_addr()?);
    let process_started = Arc::new(AtomicBool::new(false));
    let output_ready = Arc::new(tokio::sync::Notify::new());
    let drain_read_ready = Arc::new(tokio::sync::Notify::new());
    let exec_server = tokio::spawn(serve_exec_with_pushed_events(
        listener,
        scenario,
        Arc::clone(&process_started),
        Arc::clone(&output_ready),
        Arc::clone(&drain_read_ready),
    ));
    let mut builder = test_codex().with_exec_server_url(exec_server_url);
    if matches!(scenario, PushedExecScenario::OutputOpenWhenCancelled) {
        builder = builder.with_cloud_config_bundle(
            CloudConfigBundleFixture::loader_with_enterprise_requirement(
                "[features]\nunified_exec = false\nshell_tool = true\n",
            ),
        );
    }
    let mut builder = builder.with_config(move |config| {
        config.project_doc_max_bytes = 0;
        if matches!(scenario, PushedExecScenario::CodexPathDisabledFeature) {
            config
                .features
                .disable(Feature::LoginShellPackagePath)
                .expect("disable login shell package PATH");
        } else if !matches!(scenario, PushedExecScenario::CodexPathDefaultFeature) {
            config
                .features
                .enable(Feature::LoginShellPackagePath)
                .expect("enable login shell package PATH");
        }
        if matches!(scenario, PushedExecScenario::CodexPathWithExplicitOverride) {
            config
                .permissions
                .shell_environment_policy
                .r#set
                .insert("PATH".to_string(), explicit_path.to_string());
        }
    });
    let test = expect_startup(builder.build(&server)).await;

    let turn_permission_profile = if deny_read {
        let mut filesystem = FileSystemSandboxPolicy::read_only();
        if matches!(scenario, PushedExecScenario::DenyOldLinuxWithWritableRoot) {
            filesystem.entries[0].access = FileSystemAccessMode::Write;
        }
        filesystem.entries.extend(
            [
                FileSystemPath::Special {
                    value: FileSystemSpecialPath::project_roots(Some("secret.txt".into())),
                },
                FileSystemPath::GlobPattern {
                    pattern: project_roots_glob_pattern("*.token".as_ref()),
                },
            ]
            .map(|path| FileSystemSandboxEntry::new(path, FileSystemAccessMode::Deny)),
        );
        if matches!(scenario, PushedExecScenario::DenyOldLinuxWithWritableRoot) {
            let cwd = PathUri::parse("file:///workspace")?;
            let context = FileSystemSandboxPolicyContext {
                cwd: &cwd,
                workspace_roots: std::slice::from_ref(&cwd),
                user_home_dir: None,
                temporary_directories: None,
            };
            filesystem = filesystem.for_approved_command(&context);
            assert_eq!(filesystem.for_approved_command(&context), filesystem);
        }
        PermissionProfile::from_runtime_permissions(&filesystem, NetworkSandboxPolicy::Enabled)
    } else if foreign_cwd {
        PermissionProfile::workspace_write()
    } else {
        PermissionProfile::Disabled
    };
    let (sandbox_policy, permission_profile) =
        turn_permission_fields(turn_permission_profile.clone(), test.config.cwd.as_path());
    test.codex
        .start_or_steer_turn(
            TurnInputRequest::user_input(vec![UserInput::Text {
                text: "run a one-shot remote command".into(),
                text_elements: Vec::new(),
            }])
            .with_thread_settings(ThreadSettingsOverrides {
                environments: (foreign_cwd || deny_read).then(|| {
                    let cwd = PathUri::parse(if foreign_cwd {
                        "file:///C:/workspace"
                    } else {
                        "file:///workspace"
                    })
                    .expect("valid executor cwd");
                    let mut workspace_roots = vec![cwd.clone()];
                    if foreign_cwd {
                        workspace_roots.push(
                            PathUri::parse("file:///D:/other-workspace")
                                .expect("valid Windows workspace root"),
                        );
                    }
                    TurnEnvironmentRequests::new(
                        test.config.cwd.clone(),
                        vec![TurnEnvironmentRequest {
                            environment_id: codex_exec_server::REMOTE_ENVIRONMENT_ID.to_string(),
                            cwd,
                            workspace_roots,
                            config: EnvironmentConfigState::FromThread,
                        }],
                    )
                }),
                approval_policy: Some(if deny_read {
                    AskForApproval::OnRequest
                } else {
                    AskForApproval::Never
                }),
                sandbox_policy: Some(sandbox_policy),
                permission_profile,
                model: Some(test.session_configured.model.clone()),
                effort: Some(None),
                ..Default::default()
            }),
        )
        .await?;
    let mut saw_exec_command_begin = false;
    let mut exec_command_begin_command = None;
    let mut command_end = None;
    let mut stopped = false;
    let mut turn_finished = false;
    let mut drain_poll_started = false;
    let wait_for_end =
        finish_at_deadline || finish_at_final_poll || cancel_after_exit || terminate_after_exit;
    let event_timeout = if finish_at_deadline
        || finish_at_final_poll
        || terminate_after_exit
        || resumable_cancel
        || output_after_yield
    {
        STARTUP_TIMEOUT
    } else {
        Duration::from_secs(/*secs*/ 5)
    };
    loop {
        let event = timeout(event_timeout, test.codex.next_event())
            .await
            .context("turn should complete")??
            .msg;
        match event {
            EventMsg::ExecCommandBegin(event) if event.call_id == CALL_ID => {
                saw_exec_command_begin = true;
                exec_command_begin_command = Some(event.command);
                if cancel_after_exit || output_after_yield || terminate_initial_collection {
                    // Storage follows the streaming subscription, so the fixture's
                    // exit and tail cannot race ahead of the cancellation trigger.
                    timeout(STARTUP_TIMEOUT, async {
                        while test.codex.list_background_terminals().await.is_empty() {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await?;
                    output_ready.notify_one();
                }
            }
            EventMsg::ExecApprovalRequest(approval) if deny_read => {
                assert_eq!(approval.call_id, CALL_ID);
                test.codex
                    .submit(Op::ExecApproval {
                        id: approval.effective_approval_id(),
                        turn_id: None,
                        decision: ReviewDecision::Approved,
                    })
                    .await?;
            }
            EventMsg::ExecCommandOutputDelta(event)
                if (cancel_after_exit || terminate_after_exit)
                    && event.call_id == CALL_ID
                    && !stopped
                    && String::from_utf8_lossy(&event.chunk).contains("remote output") =>
            {
                // The exit precedes this output in the executor event stream.
                if cancel_after_exit {
                    test.codex.submit(Op::Interrupt).await?;
                } else {
                    assert!(
                        test.codex
                            .terminate_background_terminal(1000, /*expected_invocation*/ None)
                            .await
                    );
                }
                stopped = true;
            }
            EventMsg::RawResponseItem(raw)
                if finish_at_deadline
                    && matches!(&raw.item, ResponseItem::FunctionCallOutput { call_id, .. } if call_id.as_deref() == Some(DRAIN_POLL_CALL_ID)) =>
            {
                output_ready.notify_one();
            }
            EventMsg::RawResponseItem(raw)
                if ((terminate_after_exit && !terminate_initial_collection)
                    || finish_at_deadline
                    || finish_at_final_poll
                    || output_after_yield)
                    && matches!(&raw.item, ResponseItem::FunctionCallOutput { call_id, .. } if call_id.as_deref() == Some(CALL_ID)) =>
            {
                // Release exit/output only after the initial exec_command yielded.
                output_ready.notify_one();
            }
            EventMsg::ExecCommandEnd(event) if event.call_id == CALL_ID => {
                command_end = Some(event);
            }
            EventMsg::TurnAborted(_) if cancel_after_exit => {
                turn_finished = true;
            }
            EventMsg::TurnComplete(_) if finish_at_deadline && !drain_poll_started => {
                timeout(STARTUP_TIMEOUT, drain_read_ready.notified()).await?;
                test.codex
                    .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
                        text: "Poll the command.".into(),
                        text_elements: Vec::new(),
                    }]))
                    .await?;
                drain_poll_started = true;
            }
            EventMsg::TurnComplete(_) if !cancel_after_exit => turn_finished = true,
            _ => {}
        }
        if turn_finished && (!wait_for_end || command_end.is_some()) {
            break;
        }
    }
    if wait_for_end {
        assert_eq!(
            command_end.map(|end| (end.exit_code, end.aggregated_output)),
            Some((0, COMPLETE_OUTPUT.to_string()))
        );
        assert!(test.codex.list_background_terminals().await.is_empty());
    }
    if matches!(
        scenario,
        PushedExecScenario::DenyOldLinux | PushedExecScenario::DenyOldLinuxWithWritableRoot
    ) {
        let request = response_mock.last_request().context("upgrade response")?;
        let (output, _) = request
            .function_call_output_content_and_success(CALL_ID)
            .context("upgrade output")?;
        assert!(
            output
                .expect("upgrade rejection should include output")
                .contains("upgrade the exec-server")
        );
        assert!(!process_started.load(Ordering::SeqCst));
        exec_server.abort();
        return Ok(());
    }
    if matches!(
        scenario,
        PushedExecScenario::RejectedLongWindowsDangerousCommand
    ) {
        let request = response_mock
            .last_request()
            .context("model should receive the dangerous-command rejection")?;
        let (output, success) = request
            .function_call_output_content_and_success(CALL_ID)
            .context("dangerous-command rejection should be model visible")?;
        assert_ne!(success, Some(true));
        let output = output.context("dangerous-command rejection should contain text")?;
        assert!(output.len() < 1_000);
        assert!(output.contains("chars truncated"));
        exec_server.abort();
        return Ok(());
    }
    let exec_server_result = timeout(Duration::from_secs(5), exec_server)
        .await
        .context("fake exec-server should observe process cleanup")??;
    assert_eq!(
        exec_server_result.process_start["params"]["metadata"],
        json!({
            "threadId": test.session_configured.thread_id,
            "toolCallId": CALL_ID,
        }),
    );
    if resumable_cancel {
        assert_eq!(exec_server_result.process_read_requests, 1);
        // The producer is closed without another poll; its unread output stays collectable.
        assert!(
            test.codex
                .terminate_background_terminal(1000, /*expected_invocation*/ None)
                .await
        );
    }
    if cancel_after_exit || terminate_after_exit {
        assert!(stopped);
        assert_eq!(
            exec_server_result.process_read_requests,
            usize::from(resumable_cancel)
        );
        if !terminate_initial_collection {
            return Ok(());
        }
    }
    if matches!(scenario, PushedExecScenario::CodexPath) {
        let argv = &exec_server_result.process_start["params"]["argv"];
        assert_eq!(argv[0], "/bin/zsh");
        assert_eq!(argv[1], "-lc");
        let script = argv[2]
            .as_str()
            .context("shell command should contain a script")?;
        assert!(script.contains("export PATH=/executor/codex-path"));
        assert!(script.contains("export PATH=/executor/extra-tools"));
        assert!(script.ends_with("; sh -c 'command -v rg'"));
        assert_eq!(script.lines().count(), 1);
        assert_eq!(
            exec_command_begin_command,
            Some(vec![
                "/bin/zsh".to_string(),
                "-lc".to_string(),
                "sh -c 'command -v rg'".to_string()
            ])
        );
    } else if matches!(
        scenario,
        PushedExecScenario::CodexPathDefaultFeature
            | PushedExecScenario::CodexPathDisabledFeature
            | PushedExecScenario::CodexPathWithExplicitOverride
            | PushedExecScenario::UnusableCodexPath
    ) {
        let params = &exec_server_result.process_start["params"];
        let expected = vec!["/bin/zsh", "-lc", "sh -c 'command -v rg'"];
        assert_eq!(params["argv"], json!(expected));
        assert_eq!(
            exec_command_begin_command,
            Some(expected.into_iter().map(str::to_string).collect())
        );
        if matches!(scenario, PushedExecScenario::CodexPathWithExplicitOverride) {
            assert_eq!(params["envPolicy"]["set"]["PATH"], explicit_path);
        }
    } else if matches!(scenario, PushedExecScenario::Complete) && !foreign_cwd {
        assert_eq!(
            exec_server_result.process_start["params"]["argv"],
            json!(["/bin/zsh", "-lc", "pwd"])
        );
    }
    if foreign_cwd {
        let params = &exec_server_result.process_start["params"];
        assert_eq!(params["cwd"], "file:///C:/workspace");
        assert_eq!(params["sandbox"], Value::Null);
    }
    let request = response_mock
        .last_request()
        .context("model should receive the exec_command output")?;
    let output_call_id = if output_after_yield || finish_at_final_poll || finish_at_deadline {
        let (initial, _) = request
            .function_call_output_content_and_success(CALL_ID)
            .context("initial collection")?;
        let initial = initial.context("initial output")?;
        assert!(initial.contains("Process running with session ID 1000"));
        if output_after_yield {
            assert!(initial.contains("pushed "));
        }
        assert!(
            !test
                .codex
                .terminate_background_terminal(1000, /*expected_invocation*/ None)
                .await
        );
        POLL_CALL_ID
    } else {
        CALL_ID
    };
    if finish_at_deadline {
        let (pending, _) = request
            .function_call_output_content_and_success(DRAIN_POLL_CALL_ID)
            .context("poll during the final read should yield")?;
        let pending = pending.context("poll should contain buffered output")?;
        assert!(pending.contains("Process running with session ID 1000"));
        assert!(pending.contains("pushed "));
    }
    let (output, success) = request
        .function_call_output_content_and_success(output_call_id)
        .context("exec_command output should be model visible")?;
    let output = output.context("exec_command output should contain text")?;
    let process_read_requests = exec_server_result.process_read_requests;
    match scenario {
        PushedExecScenario::OutputAfterExit
        | PushedExecScenario::OutputAfterRecoveredExit
        | PushedExecScenario::OutputOpenAtDeadline
        | PushedExecScenario::OutputOpenAtFinalPoll
        | PushedExecScenario::OutputOpenWhenCancelled
        | PushedExecScenario::OutputOpenWhenResumableCancelled
        | PushedExecScenario::OutputOpenWhenTerminated
        | PushedExecScenario::OutputOpenWhenTerminatedBeforeYield => {
            assert_ne!(success, Some(false));
            assert!(saw_exec_command_begin);
            assert!(output.contains("Process exited with code 0"));
            assert!(
                output.contains(if output_after_yield || finish_at_deadline {
                    "remote output\n"
                } else {
                    COMPLETE_OUTPUT
                }),
                "missing remote output tail: {output}"
            );
            assert_eq!(
                process_read_requests,
                usize::from(matches!(
                    scenario,
                    PushedExecScenario::OutputAfterRecoveredExit
                        | PushedExecScenario::OutputOpenAtDeadline
                ))
            );
        }
        PushedExecScenario::Complete
        | PushedExecScenario::DenyOldLinux
        | PushedExecScenario::DenyOldLinuxWithWritableRoot
        | PushedExecScenario::CodexPath
        | PushedExecScenario::CodexPathDefaultFeature
        | PushedExecScenario::CodexPathDisabledFeature
        | PushedExecScenario::CodexPathWithExplicitOverride
        | PushedExecScenario::UnusableCodexPath => {
            assert_ne!(success, Some(false));
            assert!(saw_exec_command_begin);
            assert!(output.contains("Process exited with code 0"));
            assert!(output.contains(COMPLETE_OUTPUT));
            assert_eq!(process_read_requests, 0, "unexpected compatibility read");
        }
        PushedExecScenario::RejectedLongWindowsDangerousCommand => {
            unreachable!("dangerous command returned early")
        }
        PushedExecScenario::DirectDenied { .. } => {
            assert!(!saw_exec_command_begin);
            assert!(output.contains("Process exited with code 1"));
            assert_eq!(process_read_requests, 0, "unexpected compatibility read");
        }
        PushedExecScenario::LegacyExit => {
            assert!(!saw_exec_command_begin);
            assert!(output.contains("Process exited with code 1"));
            assert_eq!(process_read_requests, 1, "expected compatibility read");
        }
        PushedExecScenario::ReplayGap => {
            assert_ne!(success, Some(false));
            assert!(saw_exec_command_begin);
            assert_eq!(output.matches(RECOVERED_OUTPUT).count(), 1);
            assert_eq!(output.matches(RETAINED_OUTPUT).count(), 1);
            assert_eq!(process_read_requests, 1, "expected replay recovery read");
        }
    }

    Ok(())
}
