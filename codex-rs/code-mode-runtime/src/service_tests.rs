use codex_code_mode_protocol::NoopCodeModeSessionDelegate;
use std::sync::Arc;
use std::time::Duration;

use super::CellId;
use super::CodeModeNestedToolCall;
use super::CodeModeSessionDelegate;
use super::InProcessCodeModeSession;
use super::RuntimeResponse;
use super::WaitOutcome;
use super::WaitRequest;
use super::WaitToPendingOutcome;
use super::WaitToPendingRequest;
use crate::CodeModeToolKind;
use crate::ExecuteRequest;
use crate::ExecuteToPendingOutcome;
use crate::FunctionCallOutputContentItem;
use crate::ToolDefinition;
use codex_code_mode_protocol::CodeModeSession;
use codex_code_mode_protocol::CodeModeSessionCellExecutionLimits;
use codex_code_mode_protocol::CodeModeToolResult;
use codex_code_mode_protocol::NotificationFuture;
use codex_code_mode_protocol::ToolInvocationFuture;
use codex_protocol::ToolName;
use pretty_assertions::assert_eq;
use serde_json::Value as JsonValue;
use tokio::sync::Notify;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[test]
fn resolve_yield_timeout_applies_grace_before_session_limits() {
    for (max_yield_time_ms, requested_yield_time_ms, expected_timeout) in [
        (None, 0, Duration::ZERO),
        (None, 9_999, Duration::from_millis(9_999)),
        (None, 10_000, Duration::from_secs(11)),
        (None, 10_001, Duration::from_millis(11_001)),
        (Some(0), 0, Duration::ZERO),
        (Some(0), 10_000, Duration::ZERO),
        (Some(5_000), 9_999, Duration::from_secs(5)),
        (Some(10_000), 10_000, Duration::from_secs(10)),
        (Some(10_500), 10_000, Duration::from_millis(10_500)),
        (Some(11_000), 10_000, Duration::from_secs(11)),
        (Some(12_000), 10_000, Duration::from_secs(11)),
        (Some(10_500), 5_000, Duration::from_secs(5)),
        (Some(u64::MAX), u64::MAX, Duration::from_millis(u64::MAX)),
    ] {
        let session = InProcessCodeModeSession::with_limits(CodeModeSessionCellExecutionLimits {
            max_yield_time_ms,
            max_heap_size_bytes: None,
        });

        assert_eq!(
            session.resolve_yield_timeout(requested_yield_time_ms),
            expected_timeout,
            "requested {requested_yield_time_ms} ms with limit {max_yield_time_ms:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn only_timed_waits_outlive_the_shell_observation_limit() {
    let _time_guard = hold_virtual_time();
    for (args, timed) in [
        (r#"{session_ids:[1]}"#, false),
        (r#"{session_ids:[1],after:"1h"}"#, true),
        (r#"{at:"2099-05-01T12:00:00Z"}"#, true),
    ] {
        let delegate = Arc::new(ReleasableToolDelegate::default());
        let service = InProcessCodeModeSession::new();
        let started = service
            .execute(
                ExecuteRequest {
                    enabled_tools: ["exec_command", "wait_for"]
                        .into_iter()
                        .map(|name| ToolDefinition {
                            name: name.into(),
                            tool_name: ToolName::plain(name),
                            pauses_cell_deadline: true,
                            ..echo_tool()
                        })
                        .collect(),
                    yield_time_ms: Some(30_000),
                    ..execute_request(&format!(
                        r#"await tools.exec_command({{cmd:"run"}}); await tools.wait_for({args}); text("done");"#
                    ))
                },
                delegate.clone(),
                None,
            )
            .await
            .unwrap();
        let response = tokio::spawn(started.initial_response());
        wait_until_tool_started(&delegate).await.unwrap();
        tokio::time::advance(Duration::from_secs(200)).await;
        delegate.release_tool();
        wait_until_tool_started(&delegate).await.unwrap();
        tokio::time::advance(Duration::from_secs(if timed { 600 } else { 140 })).await;
        tokio::task::yield_now().await;
        delegate.release_tool();
        let result = response.await.unwrap().unwrap();
        if timed {
            assert!(
                matches!(
                    result,
                    RuntimeResponse::Result {
                        error_text: None,
                        ..
                    }
                ),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(result, RuntimeResponse::Yielded { .. }),
                "{result:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn steer_flushes_native_wait_but_does_not_block_on_a_stalled_callback() {
    let _time_guard = hold_virtual_time();
    for stalled in [false, true] {
        let delegate = Arc::new(ReleasableToolDelegate::default());
        let service = InProcessCodeModeSession::new();
        let signal = CancellationToken::new();
        let started = service
            .execute(
                ExecuteRequest {
                    enabled_tools: vec![ToolDefinition {
                        name: "wait_for".into(),
                        tool_name: ToolName::plain("wait_for"),
                        pauses_cell_deadline: true,
                        ..echo_tool()
                    }],
                    yield_time_ms: Some(30_000),
                    ..execute_request(r#"await tools.wait_for({after:"1d"}); text("steered");"#)
                },
                delegate.clone(),
                Some(signal.clone()),
            )
            .await
            .unwrap();
        let response = tokio::spawn(started.initial_response());
        wait_until_tool_started(&delegate).await.unwrap();
        signal.cancel();
        tokio::task::yield_now().await;
        assert!(!response.is_finished());
        if stalled {
            tokio::time::advance(Duration::from_secs(2)).await;
            assert!(matches!(
                response.await.unwrap().unwrap(),
                RuntimeResponse::Yielded { .. }
            ));
            delegate.release_tool();
        } else {
            delegate.release_tool();
            assert!(matches!(
                response.await.unwrap().unwrap(),
                RuntimeResponse::Result {
                    error_text: None,
                    ..
                }
            ));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn interrupt_yields_execute_and_wait_without_stopping_the_cell() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service: Arc<dyn CodeModeSession> = Arc::new(InProcessCodeModeSession::new());
    let execute_signal = CancellationToken::new();
    let started = service
        .execute(
            ExecuteRequest {
                enabled_tools: vec![ToolDefinition {
                    pauses_cell_deadline: true,
                    ..echo_tool()
                }],
                source: r#"await tools.echo({}); text("done");"#.to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            delegate.clone(),
            Some(execute_signal.clone()),
        )
        .await
        .unwrap();
    let response = tokio::spawn(started.initial_response());
    wait_until_tool_started(&delegate).await.unwrap();
    execute_signal.cancel();
    assert_eq!(
        response.await.unwrap().unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        }
    );

    let wait_signal = CancellationToken::new();
    let response = tokio::spawn({
        let service = Arc::clone(&service);
        let wait_signal = wait_signal.clone();
        async move {
            service
                .wait(
                    WaitRequest {
                        cell_id: cell_id("1"),
                        yield_time_ms: 60_000,
                        max_output_tokens: None,
                    },
                    Some(wait_signal),
                )
                .await
        }
    });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(121)).await;
    assert!(!response.is_finished());
    wait_signal.cancel();
    assert_eq!(
        response.await.unwrap().unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );

    delegate.release_tool();
    let response = tokio::spawn({
        let service = Arc::clone(&service);
        async move {
            service
                .wait(
                    WaitRequest {
                        cell_id: cell_id("1"),
                        yield_time_ms: 60_000,
                        max_output_tokens: None,
                    },
                    /*preempt*/ None,
                )
                .await
        }
    });
    assert_eq!(
        response.await.unwrap().unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "done".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn execute_waits_for_nested_tool_during_yield_grace() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();
    let request = ExecuteRequest {
        enabled_tools: vec![echo_tool()],
        source: r#"await tools.echo({}); text("done");"#.to_string(),
        yield_time_ms: Some(10_000),
        ..execute_request("")
    };
    let started = service
        .execute(request, delegate.clone(), /*preempt*/ None)
        .await
        .unwrap();
    let response = tokio::spawn(started.initial_response());
    wait_until_tool_started(&delegate).await.unwrap();
    tokio::time::advance(Duration::from_millis(10_500)).await;
    delegate.release_tool();
    let response = response.await.unwrap().unwrap();

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "done".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn execute_and_wait_clamp_yield_grace_without_stopping_the_cell() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::with_limits(CodeModeSessionCellExecutionLimits {
        max_yield_time_ms: Some(/*value*/ 10_000),
        max_heap_size_bytes: None,
    });
    let started = service
        .execute(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"await tools.echo({}); text("done");"#.to_string(),
                yield_time_ms: None,
                ..execute_request("")
            },
            delegate.clone(),
            /*preempt*/ None,
        )
        .await
        .unwrap();
    let initial_response = tokio::spawn(started.initial_response());
    wait_until_tool_started(&delegate).await.unwrap();

    tokio::time::advance(Duration::from_millis(9_999)).await;
    assert!(!initial_response.is_finished());
    tokio::time::advance(Duration::from_millis(/*millis*/ 1)).await;
    assert_eq!(
        initial_response.await.unwrap().unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        }
    );

    let wait_response = service
        .begin_wait(
            WaitRequest {
                cell_id: cell_id("1"),
                yield_time_ms: 10_000,
                max_output_tokens: None,
            },
            /*preempt*/ None,
            /*liveness*/ None,
        )
        .await;
    let wait_response = tokio::spawn(wait_response);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(/*secs*/ 10)).await;
    assert_eq!(
        wait_response.await.unwrap().unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );

    delegate.release_tool();
    let completion = service
        .begin_wait(
            WaitRequest {
                cell_id: cell_id("1"),
                yield_time_ms: 10_000,
                max_output_tokens: None,
            },
            /*preempt*/ None,
            /*liveness*/ None,
        )
        .await;
    let completion = tokio::spawn(completion);
    assert_eq!(
        completion.await.unwrap().unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "done".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn wait_waits_for_nested_tool_during_yield_grace() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();
    let initial_response = service
        .execute_to_pending(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"await tools.echo({}); text("done");"#.to_string(),
                ..execute_request("")
            },
            delegate.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        initial_response,
        ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            pending_tool_call_ids: vec!["tool-1".to_string()],
        }
    );
    let response = service
        .begin_wait(
            WaitRequest {
                cell_id: cell_id("1"),
                yield_time_ms: 10_000,
                max_output_tokens: None,
            },
            /*preempt*/ None,
            /*liveness*/ None,
        )
        .await;
    let response = tokio::spawn(response);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(10_500)).await;
    delegate.release_tool();
    let response = response.await.unwrap();

    assert_eq!(
        response.unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "done".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn zero_yield_limit_is_immediate_and_scoped_to_its_session() {
    let _time_guard = hold_virtual_time();
    let zero_delegate = Arc::new(ReleasableToolDelegate::default());
    let zero_session = InProcessCodeModeSession::with_limits(CodeModeSessionCellExecutionLimits {
        max_yield_time_ms: Some(/*value*/ 0),
        max_heap_size_bytes: None,
    });
    let limited_delegate = Arc::new(ReleasableToolDelegate::default());
    let limited_session =
        InProcessCodeModeSession::with_limits(CodeModeSessionCellExecutionLimits {
            max_yield_time_ms: Some(/*value*/ 10),
            max_heap_size_bytes: None,
        });
    let request = ExecuteRequest {
        enabled_tools: vec![echo_tool()],
        source: "await tools.echo({});".to_string(),
        yield_time_ms: Some(/*value*/ 60_000),
        ..execute_request("")
    };
    let zero_started = zero_session
        .execute(
            request.clone(),
            zero_delegate.clone(),
            /*preempt*/ None,
        )
        .await
        .unwrap();
    let limited_started = limited_session
        .execute(request, limited_delegate.clone(), /*preempt*/ None)
        .await
        .unwrap();
    let zero_response = tokio::spawn(zero_started.initial_response());
    let limited_response = tokio::spawn(limited_started.initial_response());
    wait_until_tool_started(&zero_delegate).await.unwrap();
    wait_until_tool_started(&limited_delegate).await.unwrap();
    assert!(!limited_response.is_finished());
    assert_eq!(
        zero_response.await.unwrap().unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        }
    );

    let zero_wait = zero_session
        .begin_wait(
            WaitRequest {
                cell_id: cell_id("1"),
                yield_time_ms: 60_000,
                max_output_tokens: None,
            },
            /*preempt*/ None,
            /*liveness*/ None,
        )
        .await;
    let zero_wait = tokio::spawn(zero_wait);
    assert_eq!(
        zero_wait.await.unwrap().unwrap(),
        WaitOutcome::LiveCell(RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );

    tokio::time::advance(Duration::from_millis(/*millis*/ 10)).await;
    assert_eq!(
        limited_response.await.unwrap().unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        }
    );

    zero_session.shutdown().await.unwrap();
    limited_session.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn tool_start_acknowledgement_reports_error_before_invocation() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();
    let started = service
        .execute(
            execute_request("throw 'startup failed';"),
            delegate.clone(),
            /*preempt*/ None,
        )
        .await
        .unwrap();

    let (startup, response) = tokio::join!(
        wait_until_tool_started(&delegate),
        started.initial_response(),
    );
    assert_eq!(startup, Err("cell closed before nested tool started"));
    assert_eq!(
        response.unwrap(),
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: Some("startup failed".to_string()),
        }
    );
}

#[tokio::test(start_paused = true)]
async fn tool_start_acknowledgement_reports_termination_before_invocation() {
    let _time_guard = hold_virtual_time();
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();
    let started = service
        .execute(
            execute_request("await new Promise(() => {});"),
            delegate.clone(),
            /*preempt*/ None,
        )
        .await
        .unwrap();

    let (startup, terminated) = tokio::join!(
        wait_until_tool_started(&delegate),
        service.terminate(cell_id("1").into()),
    );
    assert_eq!(startup, Err("cell closed before nested tool started"));
    let response = RuntimeResponse::Terminated {
        figure_usage: Default::default(),
        code_mode_host_duration: None,
        cell_id: cell_id("1"),
        content_items: Vec::new(),
    };
    assert_eq!(terminated.unwrap(), WaitOutcome::LiveCell(response.clone()));
    assert_eq!(started.initial_response().await.unwrap(), response);
}

fn hold_virtual_time() -> oneshot::Sender<()> {
    // A live blocking task prevents Tokio's paused clock from auto-advancing while
    // we await the V8 thread. Tests advance time explicitly; dropping the guard
    // releases the task even if the test panics or is cancelled.
    let (guard, released) = oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let _ = released.blocking_recv();
    });
    guard
}

async fn wait_until_tool_started(delegate: &ReleasableToolDelegate) -> Result<(), &'static str> {
    tokio::select! {
        biased;
        _ = delegate.tool_started.notified() => Ok(()),
        _ = delegate.cell_closed.cancelled() => Err("cell closed before nested tool started"),
    }
}

#[derive(Default)]
struct ReleasableToolDelegate {
    tool_release: Notify,
    tool_started: Notify,
    cell_closed: CancellationToken,
}

impl ReleasableToolDelegate {
    fn release_tool(&self) {
        self.tool_release.notify_one();
    }
}

impl CodeModeSessionDelegate for ReleasableToolDelegate {
    fn invoke_tool<'a>(
        &'a self,
        _invocation: CodeModeNestedToolCall,
        cancellation_token: CancellationToken,
    ) -> ToolInvocationFuture<'a> {
        self.tool_started.notify_one();
        Box::pin(async move {
            tokio::select! {
                _ = self.tool_release.notified() => Ok(CodeModeToolResult::from(JsonValue::Null)),
                _ = cancellation_token.cancelled() => Err("cancelled".to_string()),
            }
        })
    }

    fn notify<'a>(
        &'a self,
        _call_id: String,
        _cell_id: CellId,
        _text: String,
        _cancellation_token: CancellationToken,
    ) -> NotificationFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    fn cell_closed(&self, _cell_id: &CellId) {
        self.cell_closed.cancel();
    }
}

fn execute_request(source: &str) -> ExecuteRequest {
    ExecuteRequest {
        tool_call_id: "call_1".to_string(),
        enabled_tools: Vec::new(),
        source: source.to_string(),
        yield_time_ms: Some(1),
        max_output_tokens: None,
        fs_pauses_cell_deadline: true,
    }
}

fn cell_id(value: &str) -> CellId {
    CellId::new(value.to_string())
}

fn echo_tool() -> ToolDefinition {
    ToolDefinition {
        name: "echo".to_string(),
        tool_name: ToolName::plain("echo"),
        description: String::new(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: None,
    }
}

#[test]
fn catalog_revisions_freeze_each_cells_tools_and_isolate_sessions() {
    let service = InProcessCodeModeSession::new();
    let register = |service: &InProcessCodeModeSession, revision, description: &str| {
        let mut request = execute_request("");
        request.enabled_tools = vec![ToolDefinition {
            description: description.to_string(),
            ..echo_tool()
        }];
        service.runtime_request(request, Some(revision))
    };
    let first = register(&service, 1, "first").unwrap();
    let hit = service
        .runtime_request(execute_request(""), Some(1))
        .unwrap();
    assert!(Arc::ptr_eq(&first.enabled_tools, &hit.enabled_tools));
    let second = register(&service, 2, "second").unwrap();
    let late = register(&service, 1, "late").unwrap();
    assert_eq!(late.enabled_tools[0].description, "late");
    assert_eq!(first.enabled_tools[0].description, "first");
    assert!(register(&service, 2, "conflict").is_err());
    assert!(
        service
            .runtime_request(execute_request(""), Some(1))
            .is_err()
    );
    let hit = service
        .runtime_request(execute_request(""), Some(2))
        .unwrap();
    assert!(Arc::ptr_eq(&second.enabled_tools, &hit.enabled_tools));
    let other = InProcessCodeModeSession::new();
    assert!(other.runtime_request(execute_request(""), Some(2)).is_err());
    let shared = register(&other, 1, "second").unwrap();
    assert!(Arc::ptr_eq(
        &second.enabled_tools[0],
        &shared.enabled_tools[0]
    ));
    assert!(other.runtime_request(execute_request(""), Some(2)).is_err());
    let distinct = register(&other, 2, "distinct").unwrap();
    assert!(!Arc::ptr_eq(
        &second.enabled_tools[0],
        &distinct.enabled_tools[0]
    ));
    let weak = Arc::downgrade(&distinct.enabled_tools[0]);
    drop(other);
    assert!(weak.upgrade().is_some());
    drop(distinct);
    assert!(weak.upgrade().is_none());
    assert!(
        service
            .runtime_request(execute_request(""), /*revision*/ None)
            .unwrap()
            .enabled_tools
            .is_empty()
    );
}

async fn execute(service: &InProcessCodeModeSession, request: ExecuteRequest) -> RuntimeResponse {
    service
        .execute(
            request,
            Arc::new(NoopCodeModeSessionDelegate),
            /*preempt*/ None,
        )
        .await
        .unwrap()
        .initial_response()
        .await
        .unwrap()
}

#[tokio::test]
async fn helper_invocations_count_calls_not_mentions_or_payloads() {
    let service = InProcessCodeModeSession::with_options(
        codex_code_mode_protocol::CodeModeSessionOptions {
            report_helpers: true,
            ..Default::default()
        },
        None,
    );
    let source = r#"
        const show = text;
        for (const fn of [image, audio, generatedImage, ui, utils.replaceText]) {
            try { fn(); } catch {}
        }
        for (const fn of Object.values(fs)) {
            try { await fn(); } catch {}
        }
        try { await utils.replaceFile(); } catch {}
        try { await utils.updateJson(); } catch {}
        await stream_settled([], show);
        as_settled([]);
        content([]);
        store('marker', 'exit()');
        show(load('marker'));
        show(ui.help());
        exit();
    "#;
    let response = execute(
        &service,
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(source)
        },
    )
    .await;
    let expected: std::collections::BTreeMap<_, _> = [
        "ui",
        "ui.help",
        "utils.replaceText",
        "utils.replaceFile",
        "utils.updateJson",
        "fs.readFile",
        "fs.writeFile",
        "fs.chmod",
        "fs.copyFile",
        "fs.rename",
        "fs.mkdir",
        "fs.rm",
    ]
    .into_iter()
    .map(|key| (format!("js.{key}"), 1))
    .collect();
    assert_eq!(response.figure_usage().invocations, expected);
}

#[tokio::test]
async fn cd_only_survives_successful_cell_completion() {
    let service = InProcessCodeModeSession::with_options(
        codex_code_mode_protocol::CodeModeSessionOptions {
            report_helpers: true,
            ..Default::default()
        },
        None,
    );
    for (source, expected) in [
        ("cd('relative')", Some("relative")),
        ("cd('first'); cd('second')", None),
        ("cd('lost'); throw Error('fail')", None),
        ("cd(3)", None),
    ] {
        let RuntimeResponse::Result {
            requested_cwd,
            error_text,
            figure_usage,
            ..
        } = execute(
            &service,
            ExecuteRequest {
                yield_time_ms: None,
                ..execute_request(source)
            },
        )
        .await
        else {
            panic!("expected completion")
        };
        assert_eq!(
            figure_usage.invocations["tool.cd"],
            if source.contains("second") { 2 } else { 1 }
        );
        assert_eq!(requested_cwd.as_deref(), expected, "{source}");
        assert_eq!(error_text.is_some(), expected.is_none(), "{source}");
    }
}

#[tokio::test]
async fn synchronous_exit_returns_successfully() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"text("before"); exit(); text("after");"#.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "before".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn exit_stops_the_whole_cell_and_preserves_only_prior_writes() {
    for (label, source) in [
        ("exit inside infinite loop", r#"for (;;) { exit(); }"#),
        ("infinite loop after exit", r#"exit(); for (;;) {}"#),
        (
            "invalid helper after exit",
            r#"try { exit(); image(null); } catch { for (;;) {} }"#,
        ),
        (
            "catch and finally",
            r#"try { exit(); } catch { text("caught"); } finally { store("phase", "finally"); text("finally"); }"#,
        ),
        (
            "queued microtask",
            r#"Promise.resolve().then(() => { store("phase", "microtask"); text("microtask"); }); exit();"#,
        ),
        (
            "unawaited promise",
            r#"Promise.resolve().then(() => exit()).catch(() => text("caught")); await new Promise(() => {});"#,
        ),
        (
            "async module",
            r#"await Promise.resolve(); try { exit(); } finally { text("finally"); }"#,
        ),
        (
            "parallel promises",
            r#"await Promise.all([Promise.resolve().then(() => exit()), Promise.resolve().then(() => { store("phase", "sibling"); text("sibling"); })]);"#,
        ),
        (
            "text toJSON",
            r#"try { text({ toJSON() { exit(); } }); } catch { text("caught"); } finally { text("finally"); }"#,
        ),
        (
            "store toJSON",
            r#"try { store("phase", { toJSON() { exit(); } }); } catch { text("caught"); } finally { text("finally"); }"#,
        ),
        (
            "store key coercion",
            r#"try { store({ toString() { exit(); } }, "late"); } catch { text("caught"); } finally { text("finally"); }"#,
        ),
        (
            "image getter",
            r#"try { image({ get image_url() { exit(); } }); } catch { text("caught"); } finally { text("finally"); }"#,
        ),
        (
            "exception stack getter",
            r#"store("phase", "before formatting");
throw {
    get stack() { store("phase", "before"); exit(); for (;;) {} },
    toString() { for (;;) {} }
};"#,
        ),
    ] {
        let service = InProcessCodeModeSession::new();
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            execute(
                &service,
                ExecuteRequest {
                    source: format!(
                        r#"store("phase", "before"); text("before"); {source} store("phase", "after"); text("after");"#
                    ),
                    yield_time_ms: Some(30_000),
                    ..execute_request("")
                },
            ),
        )
        .await
        .unwrap_or_else(|_| panic!("exit did not stop {label}"));
        assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: vec![FunctionCallOutputContentItem::InputText {
                    text: "before".to_string(),
                }],
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: None,
            },
            "{label}"
        );

        let response = execute(
            &service,
            ExecuteRequest {
                yield_time_ms: None,
                ..execute_request(r#"text(load("phase"));"#)
            },
        )
        .await;
        assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("2"),
                content_items: vec![FunctionCallOutputContentItem::InputText {
                    text: "before".to_string(),
                }],
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: None,
            },
            "{label}: next cell"
        );
    }
}

#[tokio::test]
async fn exit_after_yield_and_tool_response_finishes_successfully() {
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();
    let yield_signal = CancellationToken::new();
    let started = service
        .execute(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"
text("before yield");
await tools.echo({});
store("phase", "after tool");
text("after tool");
try { exit(); } catch { text("caught"); } finally { text("finally"); }
text("after exit");
"#
                .to_string(),
                yield_time_ms: Some(30_000),
                ..execute_request("")
            },
            delegate.clone(),
            Some(yield_signal.clone()),
        )
        .await
        .unwrap();
    let response = tokio::spawn(started.initial_response());
    wait_until_tool_started(&delegate).await.unwrap();
    yield_signal.cancel();
    assert_eq!(
        response.await.unwrap().unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "before yield".to_string(),
            }],
        }
    );
    delegate.release_tool();
    let actual = service
        .wait(
            WaitRequest {
                max_output_tokens: None,
                cell_id: cell_id("1"),
                yield_time_ms: 30_000,
            },
            /*preempt*/ None,
        )
        .await
        .unwrap();
    assert_eq!(
        actual,
        WaitOutcome::LiveCell(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "after tool".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: actual.result_buffered_for().unwrap(),
            error_text: None,
        })
    );
    assert_eq!(
        execute(
            &service,
            ExecuteRequest {
                yield_time_ms: None,
                ..execute_request(r#"text(load("phase"));"#)
            },
        )
        .await,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("2"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "after tool".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn stored_values_are_shared_between_cells_but_not_sessions() {
    let first_session = InProcessCodeModeSession::new();
    let second_session = InProcessCodeModeSession::new();

    let write_response = execute(
        &first_session,
        ExecuteRequest {
            source: r#"store("key", "visible");"#.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    let same_session = execute(
        &first_session,
        ExecuteRequest {
            source: r#"text(String(load("key")));"#.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let other_session = execute(
        &second_session,
        ExecuteRequest {
            source: r#"text(String(load("key")));"#.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        write_response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
    assert_eq!(
        same_session,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("2"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "visible".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
    assert_eq!(
        other_session,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "undefined".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn missing_load_hint_is_specific_to_a_failed_helper_call() {
    let service = InProcessCodeModeSession::new();
    for (source, missing) in [
        (
            r#"load("optional"); const key = "run"; eval(load(key))()"#,
            true,
        ),
        (r#"load("optional"); eval("42")()"#, false),
        (
            r#"store("run", 42); load("optional"); eval(load("run"))()"#,
            false,
        ),
    ] {
        let request = ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(source)
        };
        let RuntimeResponse::Result {
            error_text: Some(error),
            ..
        } = execute(&service, request).await
        else {
            panic!("expected a failed call for {source}");
        };
        assert!(
            error.starts_with("TypeError: eval(...) is not a function"),
            "{error}"
        );
        assert_eq!(error.contains("returned undefined"), missing, "{error}");
        if missing {
            assert!(
                error.contains(r#"load("run") returned undefined"#),
                "{error}"
            );
        }
    }
}

#[tokio::test]
async fn storing_undefined_preserves_the_previous_value() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
store("key", null);
try {
  store("key", undefined);
} catch (error) {
  text(String(error));
}
text(load("key"));
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputText {
                    text: "Unable to store \"key\". Only plain serializable objects can be stored."
                        .to_string(),
                },
                FunctionCallOutputContentItem::InputText {
                    text: "null".to_string(),
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn json_conversion_rejects_serde_markers_without_poisoning_sessions() {
    let first = InProcessCodeModeSession::new();
    let second = InProcessCodeModeSession::new();
    let source = r#"
store("healthy", 42);
function rejects(value, message) {
    let error;
    try { store("healthy", value); } catch (e) { error = String(e); }
    if (!message.test(error ?? "")) throw new Error(`expected ${message}; got ${error ?? "no error"}`);
}
const keys = ["$serde_json::private::RawValue", "$serde_json::private::Number"];
for (const key of keys) {
    for (const value of [
        {[key]: "123"},
        {first: 0, [key]: "null"},
        [{[key]: "123"}],
        JSON.parse('{"\\u0024' + key.slice(1) + '":"123"}'),
    ]) rejects(value, /reserved JSON object key/);

    // Marker text in strings and longer keys must remain valid.
    const literal = ['{"' + key + '":"123"}', {['prefix"' + key]: key}];
    store("literal", literal);
    if (JSON.stringify(load("literal")) !== JSON.stringify(literal)) throw "changed literal";
}
for (const segments of [2, 5]) {
    let encoded = "0";
    for (let i = 0; i < segments; i++) {
        encoded = "[".repeat(80) + encoded + "]".repeat(80);
        if (i < segments - 1) encoded = JSON.stringify({[keys[0]]: encoded});
    }
    // Exercise Serde's depth reset without first requiring a deep V8 object.
    rejects({[keys[0]]: encoded}, /reserved JSON object key/);
}
let value = 0;
for (let depth = 1; depth <= 160; depth++) {
    value = [value];
    if (depth === 127) {
        try {
            store("boundary", value);
            if (JSON.stringify(load("boundary")) !== JSON.stringify(value)) throw "changed boundary";
        } catch (e) {
            // V8 can reach its stack limit before Serde's depth limit on Windows.
            if (!String(e).includes("Maximum call stack size exceeded")) throw e;
        }
    }
    if (depth === 128 || depth === 160) rejects(value, /recursion limit exceeded|Maximum call stack size exceeded/);
}
const normal = {toJSON() { return [undefined, NaN, Infinity, 1.25, 1e100]; }};
store("normal", normal);
if (JSON.stringify(load("normal")) !== JSON.stringify(normal)) throw "changed normal JSON";
text("ok");
store("healthy", {[keys[0]]: "null"});
"#;

    for (session, source, expected_text, expected_error) in [
        (
            &second,
            r#"store("healthy", 42); text(load("healthy"));"#,
            "42",
            None,
        ),
        (
            &first,
            source,
            "ok",
            Some("failed to serialize JavaScript value: reserved JSON object key"),
        ),
        (&first, r#"text(load("healthy"));"#, "42", None),
        (&second, r#"text(load("healthy"));"#, "42", None),
    ] {
        let response = execute(
            session,
            ExecuteRequest {
                yield_time_ms: None,
                ..execute_request(source)
            },
        )
        .await;
        let RuntimeResponse::Result {
            content_items,
            error_text,
            ..
        } = response
        else {
            panic!("unexpected response: {response:?}");
        };
        assert_eq!(
            (content_items, error_text),
            (
                vec![FunctionCallOutputContentItem::InputText {
                    text: expected_text.to_string()
                }],
                expected_error.map(str::to_string),
            )
        );
    }
}

#[tokio::test]
async fn shutdown_interrupts_cpu_bound_cells() {
    let service = InProcessCodeModeSession::new();

    let cell = service
        .execute(
            ExecuteRequest {
                source: "while (true) {}".to_string(),
                ..execute_request("")
            },
            Arc::new(NoopCodeModeSessionDelegate),
            /*preempt*/ None,
        )
        .await
        .unwrap();
    assert_eq!(
        cell.initial_response().await.unwrap(),
        RuntimeResponse::Yielded {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        }
    );

    tokio::time::timeout(Duration::from_secs(1), service.shutdown())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn start_cell_rejects_new_cell_after_shutdown_begins() {
    let service = InProcessCodeModeSession::new();
    service.shutdown().await.unwrap();

    let error = service
        .execute(
            execute_request("text('late');"),
            Arc::new(NoopCodeModeSessionDelegate),
            /*preempt*/ None,
        )
        .await
        .err()
        .unwrap();

    assert_eq!(error, "code mode session is shutting down".to_string());
}

#[tokio::test]
async fn execute_to_pending_returns_completed_for_synchronous_results() {
    let service = InProcessCodeModeSession::new();

    let response = service
        .execute_to_pending(
            ExecuteRequest {
                source: r#"text("done");"#.to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            Arc::new(NoopCodeModeSessionDelegate),
        )
        .await
        .unwrap();

    assert_eq!(
        response,
        ExecuteToPendingOutcome::Completed(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "done".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        })
    );
}

#[tokio::test]
async fn execute_to_pending_returns_once_the_runtime_is_quiescent() {
    let service = InProcessCodeModeSession::new();

    let response = tokio::time::timeout(
        Duration::from_secs(1),
        service.execute_to_pending(
            ExecuteRequest {
                source: r#"text("before"); await new Promise(() => {});"#.to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            Arc::new(NoopCodeModeSessionDelegate),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(
        response,
        ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "before".to_string(),
            }],
            pending_tool_call_ids: Vec::new(),
        }
    );

    let termination = service.terminate(cell_id("1").into()).await.unwrap();

    assert_eq!(
        termination,
        WaitOutcome::LiveCell(RuntimeResponse::Terminated {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );
}

#[tokio::test]
async fn execute_to_pending_identifies_tool_calls_in_paused_frontier() {
    let service = InProcessCodeModeSession::new();

    let response = service
        .execute_to_pending(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"
await Promise.all([
  tools.echo({ value: "first" }),
  tools.echo({ value: "second" }),
]);
"#
                .to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            Arc::new(NoopCodeModeSessionDelegate),
        )
        .await
        .unwrap();

    assert_eq!(
        response,
        ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            pending_tool_call_ids: vec!["tool-1".to_string(), "tool-2".to_string()],
        }
    );

    let termination = service.terminate(cell_id("1").into()).await.unwrap();

    assert_eq!(
        termination,
        WaitOutcome::LiveCell(RuntimeResponse::Terminated {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );
}

#[tokio::test]
async fn wait_to_pending_returns_after_resumed_runtime_becomes_quiescent_again() {
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();

    let initial_response = service
        .execute_to_pending(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"
await tools.echo({});
text("after");
await new Promise(() => {});
"#
                .to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            delegate.clone(),
        )
        .await
        .unwrap();

    assert_eq!(
        initial_response,
        ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            pending_tool_call_ids: vec!["tool-1".to_string()],
        }
    );

    delegate.release_tool();

    let resumed_response = tokio::time::timeout(
        Duration::from_secs(1),
        service.wait_to_pending(WaitToPendingRequest {
            cell_id: cell_id("1"),
        }),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(
        resumed_response,
        WaitToPendingOutcome::LiveCell(ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "after".to_string(),
            }],
            pending_tool_call_ids: Vec::new(),
        })
    );

    let termination = service.terminate(cell_id("1").into()).await.unwrap();

    assert_eq!(
        termination,
        WaitOutcome::LiveCell(RuntimeResponse::Terminated {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
        })
    );
}

#[tokio::test]
async fn wait_to_pending_returns_completed_after_resumed_runtime_finishes() {
    let delegate = Arc::new(ReleasableToolDelegate::default());
    let service = InProcessCodeModeSession::new();

    let initial_response = service
        .execute_to_pending(
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                source: r#"
await tools.echo({});
text("done");
"#
                .to_string(),
                yield_time_ms: Some(60_000),
                ..execute_request("")
            },
            delegate.clone(),
        )
        .await
        .unwrap();

    assert_eq!(
        initial_response,
        ExecuteToPendingOutcome::Pending {
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            pending_tool_call_ids: vec!["tool-1".to_string()],
        }
    );

    delegate.release_tool();

    let resumed_response = tokio::time::timeout(
        Duration::from_secs(1),
        service.wait_to_pending(WaitToPendingRequest {
            cell_id: cell_id("1"),
        }),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(
        resumed_response,
        WaitToPendingOutcome::LiveCell(ExecuteToPendingOutcome::Completed(
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: vec![FunctionCallOutputContentItem::InputText {
                    text: "done".to_string(),
                }],
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: None,
            }
        ))
    );
}

#[tokio::test]
async fn catalog_globals_preserve_mutations_within_each_cell() {
    let service = InProcessCodeModeSession::new();
    let source = r#"
const entry = ALL_TOOLS[0];
const name = entry.name;
entry.name = "local";
const callback = tools[name];
tools[name] = null;
text(JSON.stringify([name, typeof callback, ALL_TOOLS[0].name, tools[name]]));
"#;
    for _ in 0..2 {
        let response = execute(
            &service,
            ExecuteRequest {
                enabled_tools: vec![echo_tool()],
                yield_time_ms: None,
                ..execute_request(source)
            },
        )
        .await;
        let RuntimeResponse::Result {
            content_items,
            error_text: None,
            ..
        } = response
        else {
            panic!("catalog lookup failed: {response:?}");
        };
        assert_eq!(
            content_items,
            vec![FunctionCallOutputContentItem::InputText {
                text: r#"["echo","function","local",null]"#.into(),
            }]
        );
    }
}

#[tokio::test]
async fn catalog_globals_ignore_inherited_setters() {
    let service = InProcessCodeModeSession::new();
    let source = r#"
let setterCalls = 0;
Object.defineProperty(Object.prototype, "name", {
  configurable: true,
  set(value) { setterCalls++; globalThis.ALL_TOOLS = []; }
});
for (const key of ["description", "echo"]) {
  Object.defineProperty(Object.prototype, key, {
    configurable: true,
    set(value) { setterCalls++; }
  });
}
Object.defineProperty(Array.prototype, "0", {
  configurable: true,
  set(value) { setterCalls++; }
});
const entry = ALL_TOOLS[0];
const callback = tools.echo;
delete Object.prototype.name;
delete Object.prototype.description;
delete Object.prototype.echo;
delete Array.prototype[0];
text(JSON.stringify([entry.name, entry.description, typeof callback, setterCalls]));
"#;
    let response = execute(
        &service,
        ExecuteRequest {
            enabled_tools: vec![echo_tool()],
            yield_time_ms: None,
            ..execute_request(source)
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text: None,
        ..
    } = response
    else {
        panic!("catalog lookup failed: {response:?}");
    };
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: r#"["echo","","function",0]"#.into(),
        }]
    );
}

#[tokio::test]
async fn global_scope_contains_only_allowed_items() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            enabled_tools: vec![echo_tool()],
            source: "text(JSON.stringify(Object.getOwnPropertyNames(globalThis).sort()));"
                .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    let RuntimeResponse::Result {
        content_items,
        error_text: None,
        ..
    } = response
    else {
        panic!("global scope inspection failed unexpectedly: {response:?}");
    };
    let [FunctionCallOutputContentItem::InputText { text }] = content_items.as_slice() else {
        panic!("global scope inspection returned unexpected output: {content_items:?}");
    };
    let globals = serde_json::from_str::<Vec<String>>(text)
        .expect("global scope inspection should return a JSON array");
    let expected = [
        "AggregateError",
        "ALL_TOOLS",
        "Array",
        "ArrayBuffer",
        "AsyncDisposableStack",
        "BigInt",
        "BigInt64Array",
        "BigUint64Array",
        "Boolean",
        "DataView",
        "Date",
        "DisposableStack",
        "Error",
        "EvalError",
        "FinalizationRegistry",
        "Float16Array",
        "Float32Array",
        "Float64Array",
        "Function",
        "Infinity",
        "Int16Array",
        "Int32Array",
        "Int8Array",
        "Intl",
        "Iterator",
        "JSON",
        "Map",
        "Math",
        "NaN",
        "Number",
        "Object",
        "Promise",
        "Proxy",
        "RangeError",
        "ReferenceError",
        "Reflect",
        "RegExp",
        "Set",
        "String",
        "SuppressedError",
        "Symbol",
        "SyntaxError",
        "Temporal",
        "TypeError",
        "URIError",
        "Uint16Array",
        "Uint32Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "WeakMap",
        "WeakRef",
        "WeakSet",
        "__codexContentItems",
        "add_content",
        "as_settled",
        "audio",
        "cd",
        "content",
        "decodeURI",
        "decodeURIComponent",
        "encodeURI",
        "encodeURIComponent",
        "escape",
        "exit",
        "eval",
        "fs",
        "generatedImage",
        "globalThis",
        "image",
        "isFinite",
        "isNaN",
        "load",
        "parseFloat",
        "parseInt",
        "store",
        "stream_settled",
        "text",
        "tools",
        "ui",
        "undefined",
        "unescape",
        "utils",
    ];
    for global in &globals {
        assert!(
            expected.contains(&global.as_str()),
            "unexpected global {global} in {globals:?}"
        );
    }
}

#[tokio::test]
async fn js_tool_arguments_reach_the_host_as_named_fields() {
    struct EchoInput;
    impl CodeModeSessionDelegate for EchoInput {
        fn invoke_tool<'a>(
            &'a self,
            invocation: CodeModeNestedToolCall,
            _cancellation_token: CancellationToken,
        ) -> ToolInvocationFuture<'a> {
            Box::pin(async move {
                Ok(CodeModeToolResult::from(
                    invocation.input.unwrap_or(JsonValue::Null),
                ))
            })
        }

        fn notify<'a>(
            &'a self,
            _call_id: String,
            _cell_id: CellId,
            _text: String,
            _cancellation_token: CancellationToken,
        ) -> NotificationFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn cell_closed(&self, _cell_id: &CellId) {}
    }
    let enabled_tools = [
        ToolName::plain("title"),
        ToolName::plain("get_context_remaining"),
        ToolName::plain("exec_command"),
        ToolName::plain("view_image"),
        ToolName::plain("send_message_to_user_async"),
        ToolName::namespaced("collaboration", "inspect_agent"),
        ToolName::namespaced("collaboration", "interrupt_agent"),
        ToolName::namespaced("mcp__other", "title"),
    ]
    .into_iter()
    .map(|tool_name| ToolDefinition {
        name: match &tool_name.namespace {
            Some(ns) => format!("{ns}__{}", tool_name.name),
            None => tool_name.name.clone(),
        },
        tool_name,
        ..echo_tool()
    })
    .collect();
    let source = r#"
const options = Object.freeze({workdir:"src",tty:false,max_output_tokens:10});
text([
    await tools.get_context_remaining(),
    await tools.get_context_remaining({}),
    await tools.title("Check"),
    await tools.title({title:"Check"}),
    await tools.exec_command("pwd", options),
    await tools.exec_command("pwd", undefined),
    await tools.view_image("a.png", {detail:"original"}),
    await tools.send_message_to_user_async("Done"),
    await tools.collaboration__inspect_agent("/root/a"),
    await tools.collaboration__interrupt_agent("/root/b"),
    await tools.mcp__other__title({value:"Other"}),
]);
for (const invalid of [
    () => tools.get_context_remaining({bad:true}),
    () => tools.title("Check", {}),
    () => tools.exec_command("pwd", {cmd:"other"}),
    () => tools.exec_command("pwd", null),
    () => tools.exec_command("pwd", {}, {}),
    () => tools.exec_command({cmd:"pwd"}, options),
    () => tools.mcp__other__title({}, {}),
]) {
    try { invalid(); } catch (e) {
        if (/takes no arguments|too many arguments|do not repeat cmd|options must be an object/.test(String(e))) continue;
        throw e;
    }
    throw Error("invalid call dispatched");
}
"#;
    let service = InProcessCodeModeSession::new();
    let response = service
        .execute(
            ExecuteRequest {
                enabled_tools,
                yield_time_ms: None,
                ..execute_request(source)
            },
            Arc::new(EchoInput),
            None,
        )
        .await
        .unwrap()
        .initial_response()
        .await
        .unwrap();
    let RuntimeResponse::Result {
        content_items,
        error_text: None,
        ..
    } = response
    else {
        panic!("argument binding failed: {response:?}");
    };
    let [FunctionCallOutputContentItem::InputText { text }] = content_items.as_slice() else {
        panic!("unexpected output: {content_items:?}");
    };
    assert_eq!(
        serde_json::from_str::<JsonValue>(text).unwrap(),
        serde_json::json!([
            null, {}, {"title":"Check"}, {"title":"Check"},
            {"cmd":"pwd","workdir":"src","tty":false,"max_output_tokens":10},
            {"cmd":"pwd"}, {"path":"a.png","detail":"original"}, {"message":"Done"},
            {"target":"/root/a"}, {"target":"/root/b"}, {"value":"Other"}
        ])
    );
}

#[tokio::test]
async fn fs_invalid_arguments_reject_without_invoking_a_tool() {
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            source: r#"
const invalidCalls = [
  [() => fs.readFile(null, "utf8"), "ERR_INVALID_ARG_TYPE"],
  [() => fs.readFile("file"), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", null), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", {}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", {encoding: null}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", {encoding: "hex"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", {encoding: 123}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", {encoding: "utf8", flag: "r"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", "hex"), "ERR_INVALID_ARG_VALUE"],
  [() => fs.readFile("file", 123), "ERR_INVALID_ARG_TYPE"],
  [() => fs.readFile("file", []), "ERR_INVALID_ARG_TYPE"],
  [() => fs.writeFile("file", "append", {flag: "a"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", "hex"), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", ""), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", {encoding: "hex"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", {encoding: 123}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", {mode: "abc"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", {mode: "0o600"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.writeFile("file", "data", {mode: null}), "ERR_INVALID_ARG_TYPE"],
  [() => fs.writeFile("file", "data", {mode: -1}), "ERR_OUT_OF_RANGE"],
  [() => fs.writeFile("file", "data", {mode: 2 ** 32}), "ERR_OUT_OF_RANGE"],
  [() => fs.writeFile("file", "data", 123), "ERR_INVALID_ARG_TYPE"],
  [() => fs.writeFile("file", "data", []), "ERR_INVALID_ARG_TYPE"],
  [() => fs.writeFile("file", 12), "ERR_INVALID_ARG_TYPE"],
  [() => fs.rename("file", "bad\0name"), "ERR_INVALID_ARG_VALUE"],
  [() => fs.copyFile("src", "dest", 1), "ERR_INVALID_ARG_VALUE"],
  [() => fs.rm("dir", null), "ERR_INVALID_ARG_TYPE"],
  [() => fs.rm("dir", {recursive: 1}), "ERR_INVALID_ARG_TYPE"],
  [() => fs.mkdir("dir", {recursive: null}), "ERR_INVALID_ARG_TYPE"],
  [() => fs.mkdir("dir", true), "ERR_INVALID_ARG_TYPE"],
  [() => fs.mkdir("dir", {mode: "abc"}), "ERR_INVALID_ARG_VALUE"],
  [() => fs.mkdir("dir", []), "ERR_INVALID_ARG_TYPE"],
  [() => fs.chmod("file", "0o644"), "ERR_INVALID_ARG_VALUE"],
  [() => fs.chmod("file", 2 ** 32), "ERR_OUT_OF_RANGE"],
];
for (const [invoke, code] of invalidCalls) {
  const result = invoke();
  if (!(result instanceof Promise)) throw new Error("expected a promise");
  try { await result; } catch (err) {
    if (err instanceof Error && err.code === code) continue;
    throw err;
  }
  throw new Error("invalid arguments succeeded");
}
text([Object.keys(tools), ALL_TOOLS]);
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text: None,
        ..
    } = response
    else {
        panic!("filesystem argument validation failed: {response:?}");
    };
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: "[[],[]]".into()
        }]
    );
}

#[derive(Default)]
struct RecordingFsDelegate {
    calls: std::sync::Mutex<Vec<JsonValue>>,
}

impl CodeModeSessionDelegate for RecordingFsDelegate {
    fn invoke_tool<'a>(
        &'a self,
        invocation: CodeModeNestedToolCall,
        _cancellation_token: CancellationToken,
    ) -> ToolInvocationFuture<'a> {
        let is_read = invocation.fs_operation() == Some("readFile");
        assert_eq!(
            invocation.tool_name,
            ToolName::namespaced("__mekugi_fs", "call")
        );
        self.calls
            .lock()
            .unwrap()
            .push(invocation.input.expect("fs invocation input"));
        Box::pin(async move {
            if is_read {
                Ok(CodeModeToolResult::from(
                    serde_json::json!({ "value": "ok" }),
                ))
            } else {
                Ok(CodeModeToolResult::from(serde_json::json!({})))
            }
        })
    }

    fn notify<'a>(
        &'a self,
        _call_id: String,
        _cell_id: CellId,
        _text: String,
        _cancellation_token: CancellationToken,
    ) -> NotificationFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    fn cell_closed(&self, _cell_id: &CellId) {}
}

#[tokio::test]
async fn fs_supports_uint8_array_and_base64_encoding() {
    let delegate = Arc::new(RecordingFsDelegate::default());
    let response = InProcessCodeModeSession::new()
        .execute(
            ExecuteRequest {
                source: r#"
await fs.writeFile("raw.bin", new Uint8Array([0, 1, 2, 254, 255]));
await fs.writeFile("sub.bin", new Uint8Array([99, 72, 105, 88]).subarray(1, 3));
await fs.writeFile("b64.bin", "AP/+", { encoding: "base64" });
await fs.writeFile("b64str.bin", "aGVsbG8=", "BASE64");
await fs.readFile("raw.bin", "base64");
await fs.readFile("b64.bin", { encoding: "BASE64" });
"#
                .to_string(),
                yield_time_ms: Some(5_000),
                ..execute_request("")
            },
            delegate.clone(),
            None,
        )
        .await
        .unwrap()
        .initial_response()
        .await
        .unwrap();
    assert!(
        matches!(
            response,
            RuntimeResponse::Result {
                error_text: None,
                ..
            }
        ),
        "unexpected response: {response:?}"
    );
    let calls = delegate.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            serde_json::json!({ "op": "writeFile", "path": "raw.bin", "flag": "w", "data": "AAEC/v8=", "encoding": "base64" }),
            serde_json::json!({ "op": "writeFile", "path": "sub.bin", "flag": "w", "data": "SGk=", "encoding": "base64" }),
            serde_json::json!({ "op": "writeFile", "path": "b64.bin", "flag": "w", "data": "AP/+", "encoding": "base64" }),
            serde_json::json!({ "op": "writeFile", "path": "b64str.bin", "flag": "w", "data": "aGVsbG8=", "encoding": "base64" }),
            serde_json::json!({ "op": "readFile", "path": "raw.bin", "encoding": "base64" }),
            serde_json::json!({ "op": "readFile", "path": "b64.bin", "encoding": "base64" }),
        ]
    );
}

#[tokio::test]
async fn fs_utf8_encoding_and_null_options_forward_valid_calls() {
    let delegate = Arc::new(RecordingFsDelegate::default());
    let response = InProcessCodeModeSession::new()
        .execute(
            ExecuteRequest {
                source: r#"
await fs.readFile("a", "utf8");
await fs.readFile("b", "utf-8");
await fs.readFile("c", "UTF-8");
await fs.readFile("d", { encoding: "utf8" });
await fs.readFile("e", { encoding: "utf-8" });
await fs.readFile("f", { encoding: "UTF8" });
await fs.writeFile("w1", "v", "utf8");
await fs.writeFile("w2", "v", "utf-8");
await fs.writeFile("w3", "v", "UTF-8");
await fs.writeFile("w4", "v", { encoding: "utf8" });
await fs.writeFile("w5", "v", { encoding: "utf-8", flag: "wx" });
await fs.writeFile("w6", "v", { encoding: undefined, flag: undefined });
await fs.writeFile("w7", "v", { encoding: null });
await fs.writeFile("w8", "v", null);
await fs.writeFile("w9", "v", undefined);
await fs.writeFile("w10", "v", { mode: 0o600 });
await fs.writeFile("w11", "v", { encoding: "utf8", mode: "600" });
await fs.writeFile("w12", "v", { mode: undefined });
await fs.writeFile("w13", "v", { flag: "wx", mode: 0o640 });
await fs.mkdir("d1", null);
await fs.mkdir("d2", undefined);
await fs.mkdir("d3", { recursive: true, mode: 0o750 });
await fs.mkdir("d4", "700");
await fs.rm("r1", undefined);
"#
                .to_string(),
                yield_time_ms: Some(5_000),
                ..execute_request("")
            },
            delegate.clone(),
            None,
        )
        .await
        .unwrap()
        .initial_response()
        .await
        .unwrap();
    let RuntimeResponse::Result {
        error_text: None, ..
    } = response
    else {
        panic!("valid fs option overloads failed: {response:?}");
    };
    let calls = delegate.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            serde_json::json!({ "op": "readFile", "path": "a" }),
            serde_json::json!({ "op": "readFile", "path": "b" }),
            serde_json::json!({ "op": "readFile", "path": "c" }),
            serde_json::json!({ "op": "readFile", "path": "d" }),
            serde_json::json!({ "op": "readFile", "path": "e" }),
            serde_json::json!({ "op": "readFile", "path": "f" }),
            serde_json::json!({ "op": "writeFile", "path": "w1", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w2", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w3", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w4", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w5", "data": "v", "flag": "wx" }),
            serde_json::json!({ "op": "writeFile", "path": "w6", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w7", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w8", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w9", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w10", "data": "v", "flag": "w", "mode": 0o600 }),
            serde_json::json!({ "op": "writeFile", "path": "w11", "data": "v", "flag": "w", "mode": 0o600 }),
            serde_json::json!({ "op": "writeFile", "path": "w12", "data": "v", "flag": "w" }),
            serde_json::json!({ "op": "writeFile", "path": "w13", "data": "v", "flag": "wx", "mode": 0o640 }),
            serde_json::json!({ "op": "mkdir", "path": "d1", "recursive": false }),
            serde_json::json!({ "op": "mkdir", "path": "d2", "recursive": false }),
            serde_json::json!({ "op": "mkdir", "path": "d3", "recursive": true, "mode": 0o750 }),
            serde_json::json!({ "op": "mkdir", "path": "d4", "recursive": false, "mode": 0o700 }),
            serde_json::json!({ "op": "rm", "path": "r1", "recursive": false, "force": false }),
        ]
    );
}

#[tokio::test]
async fn replace_text_replaces_literally_and_continues_on_errors() {
    let valid_response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            source: r#"
function assertEq(actual, expected, label) {
  if (actual !== expected) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

const { replaceText } = utils;
// Single literal replacement, including special '$' replacement sequences and deletion.
assertEq(replaceText("a\nb\nc", "b", "$&$1$$`$'"), "a\n$&$1$$`$'\nc", "literal dollar");
assertEq(replaceText("keep drop keep", " drop", ""), "keep keep", "delete");
assertEq(replaceText("aaa", "aa", "b"), "ba", "non-overlapping default");
assertEq(replaceText("aaaa", "aa", "b", { expected: 2 }), "bb", "non-overlapping expected 2");
assertEq(replaceText("foo\nbar\nfoo", "foo", "baz", { expected: 2 }), "baz\nbar\nbaz", "two matches");
assertEq(replaceText("mode=off", "mode=off", "mode=manual", { expected: undefined }), "mode=manual", "undefined expected defaults to 1");
assertEq(replaceText("foo\nbar\nfoo\nbaz\nfoo\n", "foo", "FOO", { start: 3, end: 3 }), "foo\nbar\nFOO\nbaz\nfoo\n", "single-line range");
assertEq(replaceText("foo\nbar\nfoo\nbaz\nfoo\n", "foo", "FOO", { start: 2, end: 4 }), "foo\nbar\nFOO\nbaz\nfoo\n", "multi-line range");
assertEq(replaceText("foo\nbar\nfoo\nbaz\nfoo\n", "foo", "FOO", { start: 3, expected: 2 }), "foo\nbar\nFOO\nbaz\nFOO\n", "start-only range defaults end to last line");
assertEq(replaceText("foo\nbar\nfoo\nbaz\nfoo\n", "foo", "FOO", { end: 2 }), "FOO\nbar\nfoo\nbaz\nfoo\n", "end-only range defaults start to line 1");
assertEq(replaceText("a\nb\n", "a", "A", { start: 1, end: 3 }), "A\nb\n", "end past trailing-newline EOF clamps to EOF");
assertEq(replaceText("a\nb\n", "b", "B", { start: 2, end: 99 }), "a\nB\n", "start at last line with end past EOF clamps to EOF");
assertEq(replaceText("a\nb", "b", "B", { end: 99 }), "a\nB", "end-only past EOF without trailing newline clamps to EOF");
assertEq(replaceText("foo\nbar\nfoo", "foo", "FOO", { start: 3, end: 3 }), "foo\nbar\nFOO", "last line without trailing newline");
assertEq(replaceText("foo\nbar\nfoo\n", "bar\n", "", { start: 2, end: 2 }), "foo\nfoo\n", "delete full line including newline inside single-line range");
assertEq(replaceText("a\r\nb\r\na\r\n", "a", "A", { start: 3, end: 3 }), "a\r\nb\r\nA\r\n", "CRLF line counting");
assertEq(replaceText("header\rmode=off\nmode=off\n", "mode=off", "mode=manual", { start: 2, end: 2 }), "header\rmode=manual\nmode=off\n", "mixed bare CR and LF line counting");
const largeLf = "key=off\n" + ("x".repeat(79) + "\n").repeat(40000) + "key=off\n";
assertEq(replaceText(largeLf, "key=off", "key=on", { start: 1, end: 1 }).slice(0, 7), "key=on\n", "large LF-only file first-line range stays linear");
assertEq(replaceText(largeLf, "key=off", "key=on", { start: 40002, end: 40002 }).slice(-7), "key=on\n", "large LF-only file last-line range stays linear");
assertEq(replaceText("foo\nbar", "foo", "FOO", { start: undefined, end: undefined }), "FOO\nbar", "undefined start and end default to whole file");
assertEq(replaceText("\n", "\n", "x", { start: 1, end: 1 }), "x", "single newline has 1 line");

// Non-string content still throws TypeError because there is no string to return.
let contentErr;
try {
  replaceText(1, "a", "b");
} catch (err) {
  contentErr = err;
}
if (!(contentErr instanceof TypeError) || contentErr.code !== "ERR_INVALID_ARG_TYPE" || !contentErr.message.includes("content")) {
  throw new Error(`unexpected content error: ${contentErr}`);
}

// Prototype and global mutations do not affect replaceText.
String.prototype.indexOf = () => { throw new Error("tampered indexOf"); };
String.prototype.slice = () => { throw new Error("tampered slice"); };
String.prototype.charCodeAt = () => { throw new Error("tampered charCodeAt"); };
Object.keys = () => { throw new Error("tampered keys"); };
Array.prototype.push = () => { throw new Error("tampered push"); };
JSON.stringify = () => { throw new Error("tampered stringify"); };
globalThis.text = () => { throw new Error("tampered text"); };
assertEq(replaceText("hello world", "world", "mekugi", { expected: 1 }), "hello mekugi", "tamper resilient");
assertEq(replaceText("foo\nbar\nfoo", "foo", "FOO", { start: 3, end: 3 }), "foo\nbar\nFOO", "tamper resilient with line range");
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    assert_eq!(
        valid_response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );

    let continuation_response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            source: r#"
function assertEq(actual, expected, label) {
  if (actual !== expected) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

const { replaceText } = utils;
// Failed edits return content unchanged without throwing so later edits still execute.
let doc = "alpha\nbeta\ngamma";
doc = replaceText(doc, "missing", "x");
assertEq(doc, "alpha\nbeta\ngamma", "zero matches returns content");
doc = replaceText(doc, "beta", "BETA");
assertEq(doc, "alpha\nBETA\ngamma", "subsequent valid edit succeeds");

assertEq(replaceText("one\nfoo\nthree\nfoo", "foo", "bar"), "one\nfoo\nthree\nfoo", "ambiguous match returns content");
assertEq(replaceText("one\nfoo\nthree", "foo", "bar", { expected: 2 }), "one\nfoo\nthree", "fewer than expected returns content");
assertEq(replaceText("x\nx\nx\nx\nx\nx", "x", "y"), "x\nx\nx\nx\nx\nx", "more than 5 matches returns content");

// Long oldText preview truncates at 80 code units without splitting a surrogate pair.
const longOld = "a".repeat(79) + "\u{1F600}";
assertEq(utils.replaceText("body", longOld, "z"), "body", "long oldText returns content");

// Invalid oldText/newText/options record errors and return content unchanged.
assertEq(replaceText("a", null, "b"), "a", "oldText type");
assertEq(replaceText("a", "", "b"), "a", "empty oldText");
assertEq(replaceText("a", "a", 2), "a", "newText type");
assertEq(replaceText("a", "a", "b", null), "a", "null options");
assertEq(replaceText("a", "a", "b", []), "a", "array options");
assertEq(replaceText("a", "a", "b", { all: true }), "a", "unknown option");
assertEq(replaceText("a", "a", "b", { expected: "1" }), "a", "expected type");
for (const bad of [0, -1, 1.5, NaN, Infinity]) {
  assertEq(replaceText("a", "a", "b", { expected: bad }), "a", `bad expected ${bad}`);
}

// Line-range mismatch diagnostics preserve original 1-based file line numbers.
assertEq(replaceText("foo\nbar\nfoo\nfoo\n", "foo", "FOO", { start: 2, end: 4 }), "foo\nbar\nfoo\nfoo\n", "ambiguous match in range");
assertEq(replaceText("  x\n  x\n", "x", "y"), "  x\n  x\n", "indented consecutive matches report distinct lines");
assertEq(replaceText("header\rmode=off\nmode=off\n", "mode=off", "mode=manual"), "header\rmode=off\nmode=off\n", "mixed bare CR and LF diagnostic lines");
assertEq(replaceText("foo\nbar\nbaz\n", "foo", "FOO", { start: 2, end: 3 }), "foo\nbar\nbaz\n", "not found in range");
assertEq(replaceText("foo\nbar\nbaz\n", "bar\nbaz", "X", { start: 2, end: 2 }), "foo\nbar\nbaz\n", "multiline oldText crossing end bound");
assertEq(replaceText("", "foo", "bar"), "", "empty file without range still reports not found");

// Invalid start/end options record errors and return content unchanged.
assertEq(replaceText("a\nb\n", "a", "A", { start: "1" }), "a\nb\n", "start type");
assertEq(replaceText("a\nb\n", "a", "A", { end: "2" }), "a\nb\n", "end type");
for (const bad of [0, -1, 1.5, NaN, Infinity]) {
  assertEq(replaceText("a\nb\n", "a", "A", { start: bad }), "a\nb\n", `bad start ${bad}`);
  assertEq(replaceText("a\nb\n", "a", "A", { end: bad }), "a\nb\n", `bad end ${bad}`);
}
assertEq(replaceText("a\nb\nc\n", "a", "A", { start: 3, end: 2 }), "a\nb\nc\n", "start greater than end");
assertEq(replaceText("a\nb\n", "a", "A", { start: 3 }), "a\nb\n", "start past trailing-newline EOF");
assertEq(replaceText("a\nb\n", "missing", "A", { start: 1, end: 99 }), "a\nb\n", "miss with end past EOF clamps range label");
assertEq(replaceText("a\nb\n", "missing", "A", { start: 2, end: 99 }), "a\nb\n", "miss at last line with end past EOF clamps to single line");
assertEq(replaceText("", "a", "A", { start: 1 }), "", "start on empty file");
assertEq(replaceText("", "a", "A", { end: 1 }), "", "end on empty file clamps to empty window");

text(doc);
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text: Some(error_text),
        ..
    } = continuation_response
    else {
        panic!("expected combined replaceText errors: {continuation_response:?}");
    };
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: "alpha\nBETA\ngamma".into(),
        }]
    );
    let expected_preview = format!("\"{}\"...", "a".repeat(79));
    assert_eq!(
        error_text,
        [
            r#"replaceText: oldText not found (expected 1 match): "missing""#,
            r#"replaceText: expected 1 match, found 2 (lines 2, 4): "foo""#,
            r#"replaceText: expected 2 matches, found 1 (line 2): "foo""#,
            r#"replaceText: expected 1 match, found 6 (lines 1, 2, 3, 4, 5, ...): "x""#,
            &format!("replaceText: oldText not found (expected 1 match): {expected_preview}"),
            "replaceText: oldText must be a string",
            "replaceText: oldText must be a non-empty string",
            "replaceText: newText must be a string",
            "replaceText: options must be an object",
            "replaceText: options must be an object",
            "replaceText: all must be a supported option",
            "replaceText: expected must be a number",
            "replaceText: expected must be a positive safe integer",
            "replaceText: expected must be a positive safe integer",
            "replaceText: expected must be a positive safe integer",
            "replaceText: expected must be a positive safe integer",
            "replaceText: expected must be a positive safe integer",
            r#"replaceText: expected 1 match, found 2 in lines 2-4 (lines 3, 4): "foo""#,
            r#"replaceText: expected 1 match, found 2 (lines 1, 2): "x""#,
            r#"replaceText: expected 1 match, found 2 (lines 2, 3): "mode=off""#,
            r#"replaceText: oldText not found in lines 2-3 (expected 1 match): "foo""#,
            r#"replaceText: oldText not found in line 2 (expected 1 match): "bar\nbaz""#,
            r#"replaceText: oldText not found (expected 1 match): "foo""#,
            "replaceText: start must be a number",
            "replaceText: end must be a number",
            "replaceText: start must be a positive safe integer",
            "replaceText: end must be a positive safe integer",
            "replaceText: start must be a positive safe integer",
            "replaceText: end must be a positive safe integer",
            "replaceText: start must be a positive safe integer",
            "replaceText: end must be a positive safe integer",
            "replaceText: start must be a positive safe integer",
            "replaceText: end must be a positive safe integer",
            "replaceText: start must be a positive safe integer",
            "replaceText: end must be a positive safe integer",
            "replaceText: start must be <= end (2)",
            "replaceText: start must be within file line count (2)",
            r#"replaceText: oldText not found in lines 1-2 (expected 1 match): "missing""#,
            r#"replaceText: oldText not found in line 2 (expected 1 match): "missing""#,
            "replaceText: start must be within file line count (0)",
            r#"replaceText: oldText not found (expected 1 match): "a""#,
        ]
        .join("\n")
    );
}

#[tokio::test]
async fn replace_text_hints_only_explain_misses_in_the_selected_lines() {
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(
                r#"
function miss(content, oldText, options) {
  if (utils.replaceText(content, oldText, "wrong", options) !== content) {
    throw new Error("a diagnostic changed the input");
  }
}

const source = "header\rmarker\r\n  alpha\r\n\tbeta\r\n";
const range = { start: 3, end: 4 };
miss(source, "  alpha\n\tbeta", range);
miss(source, "   alpha\r\n    beta", range);
miss(source, "   alpha\n    beta", { ...range, expected: 2 });
miss("prefix alpha\nbeta", "alpha\r\nbe");
miss("prefix alpha", "   alpha");
miss("foo \nbar", "foo\nbar");
miss("a  b\nc", "a b\nc");
miss("foo\rbar", "foo\nbar");
miss("foo", "foo\n");
miss("", "   ");

const large = "x".repeat(131072) + "\nmode=off";
miss(large, "  mode=off");
miss(large, "  mode=off", { start: 2 });
miss("a\n".repeat(4097), "  a");
miss("a\n".repeat(65), "  a\n".repeat(65));
miss("target", " ".repeat(8192) + "target");

const anchor = 'call("x")\t' + "a".repeat(69) + "\u{1F600}";
const old = "z".repeat(100) + "\n" + anchor;
function tampered() { throw new Error("tampered intrinsic"); }
String.prototype.indexOf = String.prototype.slice = String.prototype.trimStart = tampered;
String.prototype.startsWith = String.prototype.endsWith = tampered;
Array.prototype.push = JSON.stringify = Object.hasOwn = tampered;
miss("longer outside\nkeep\n chosen line\rchanged", "longer outside\n\nkeep\nchosen line\nstale",
     { start: 2, end: 4 });
miss("repeated\nrepeated", "repeated\nchanged");
miss("changed\n" + anchor, old);
miss("alpha before\nalpha after", "alpha current");
miss("  setting=current", "setting=old");
miss(source, "alpha\n  be");
text(utils.replaceText("  foo", "foo", "done"));
"#,
            )
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text: Some(error),
        ..
    } = response
    else {
        panic!("expected deferred diagnostics: {response:?}");
    };
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: "  done".into(),
        }]
    );
    assert_eq!(
        error,
        [
            r#"replaceText: oldText not found in lines 3-4 (expected 1 match): "  alpha\n\tbeta"; line 3 matches ignoring CRLF"#,
            r#"replaceText: oldText not found in lines 3-4 (expected 1 match): "   alpha\r\n    beta"; line 3 matches ignoring indentation"#,
            r#"replaceText: oldText not found in lines 3-4 (expected 2 matches): "   alpha\n    beta"; line 3 matches ignoring indentation/CRLF"#,
            r#"replaceText: oldText not found (expected 1 match): "alpha\r\nbe"; line 1 matches ignoring CRLF"#,
            r#"replaceText: oldText not found (expected 1 match): "   alpha""#,
            r#"replaceText: oldText not found (expected 1 match): "foo\nbar""#,
            r#"replaceText: oldText not found (expected 1 match): "a b\nc""#,
            r#"replaceText: oldText not found (expected 1 match): "foo\nbar""#,
            r#"replaceText: oldText not found (expected 1 match): "foo\n""#,
            r#"replaceText: oldText not found (expected 1 match): "   ""#,
            r#"replaceText: oldText not found (expected 1 match): "  mode=off""#,
            r#"replaceText: oldText not found in line 2 (expected 1 match): "  mode=off"; line 2 matches ignoring indentation"#,
            r#"replaceText: oldText not found (expected 1 match): "  a""#,
            &format!(r#"replaceText: oldText not found (expected 1 match): "{}"..."#, r"  a\n".repeat(20)),
            &format!(r#"replaceText: oldText not found (expected 1 match): "{}"..."#, " ".repeat(80)),
            r#"replaceText: oldText not found in lines 2-4 (expected 1 match): "longer outside\n\nkeep\nchosen line\nstale"; nearest anchor at line 3: " chosen line""#,
            r#"replaceText: oldText not found (expected 1 match): "repeated\nchanged""#,
            &format!(r#"replaceText: oldText not found (expected 1 match): "{}"...; nearest anchor at line 2: "call(\"x\")\t{}"...; line 1 has "changed""#, "z".repeat(80), "a".repeat(69)),
            r#"replaceText: oldText not found (expected 1 match): "alpha current""#,
            r#"replaceText: oldText not found (expected 1 match): "setting=old"; similar line 1: "  setting=current""#,
            r#"replaceText: oldText not found (expected 1 match): "alpha\n  be"; line 3 matches ignoring indentation/CRLF"#,
        ]
        .join("\n")
    );
}

#[tokio::test]
async fn replace_text_errors_are_bounded_and_combine_with_throws_and_exit() {
    let service = InProcessCodeModeSession::new();

    // More than 50 failed replaceText calls cap at 50 plus an omitted summary.
    let capped = execute(
        &service,
        ExecuteRequest {
            source: r#"
for (let i = 0; i < 53; i++) {
  utils.replaceText("body", `missing-${i}`, "x");
}
text("done");
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text: Some(capped_error),
        ..
    } = capped
    else {
        panic!("expected capped errors: {capped:?}");
    };
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: "done".into(),
        }]
    );
    let capped_lines: Vec<&str> = capped_error.lines().collect();
    assert_eq!(capped_lines.len(), 51);
    assert_eq!(
        capped_lines[0],
        r#"replaceText: oldText not found (expected 1 match): "missing-0""#
    );
    assert_eq!(
        capped_lines[49],
        r#"replaceText: oldText not found (expected 1 match): "missing-49""#
    );
    assert_eq!(capped_lines[50], "... (+3 more replaceText errors)");

    // A later thrown JS error combines with earlier replaceText errors.
    let thrown = execute(
        &service,
        ExecuteRequest {
            source: r#"
utils.replaceText("body", "missing", "x");
throw new Error("boom");
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let RuntimeResponse::Result {
        error_text: Some(thrown_error),
        ..
    } = thrown
    else {
        panic!("expected combined thrown error: {thrown:?}");
    };
    assert!(
        thrown_error
            .starts_with("replaceText: oldText not found (expected 1 match): \"missing\"\n"),
        "{thrown_error}"
    );
    assert!(thrown_error.contains("Error: boom"), "{thrown_error}");

    // Calling exit() after a failed replaceText still reports the replaceText error without termination noise.
    let exited = execute(
        &service,
        ExecuteRequest {
            source: r#"
utils.replaceText("body", "missing", "x");
text("before exit");
exit();
text("after exit");
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    assert_eq!(
        exited,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("3"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "before exit".into(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: Some(
                r#"replaceText: oldText not found (expected 1 match): "missing""#.to_string(),
            ),
        }
    );
}

#[tokio::test]
async fn v8_console_is_not_exposed_on_global_this() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"text(String(Object.hasOwn(globalThis, "console")));"#.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "false".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn date_locale_string_formats_with_icu_data() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
const value = new Date("2025-01-02T03:04:05Z")
  .toLocaleString("fr-FR", {
    weekday: "long",
    month: "long",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
    timeZone: "UTC",
  });
text(value);
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "jeudi 2 janvier \u{e0} 03:04:05".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn intl_date_time_format_formats_with_icu_data() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
const formatter = new Intl.DateTimeFormat("fr-FR", {
  weekday: "long",
  month: "long",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
  timeZone: "UTC",
});
text(formatter.format(new Date("2025-01-02T03:04:05Z")));
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputText {
                text: "jeudi 2 janvier \u{e0} 03:04:05".to_string(),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn output_helpers_return_undefined() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
const returnsUndefined = [
  text("first"),
  image("data:image/png;base64,AAA"),
  audio("data:audio/wav;base64,YXVkaW8="),
].map((value) => value === undefined);
text(JSON.stringify(returnsUndefined));
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputText {
                    text: "first".to_string(),
                },
                FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,AAA".to_string(),
                    detail: Some(crate::DEFAULT_IMAGE_DETAIL),
                },
                FunctionCallOutputContentItem::InputAudio {
                    audio_url: "data:audio/wav;base64,YXVkaW8=".to_string(),
                },
                FunctionCallOutputContentItem::InputText {
                    text: "[true,true,true]".to_string(),
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn text_serializes_objects_and_content_forwards_mcp_text() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"const block = {type: "text", text: "caption", json: true};
text(block);
text(block.text);
content(block);"#
                .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: [
                r#"{"type":"text","text":"caption","json":true}"#,
                "caption",
                "caption"
            ]
            .map(|text| FunctionCallOutputContentItem::InputText { text: text.into() })
            .into(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn output_helpers_surface_input_errors() {
    for (source, expected_error) in [
        (
            "const circular = {}; circular.self = circular; text(circular);",
            "Converting circular structure to JSON",
        ),
        (
            "image({get image_url() { throw new Error('image getter failed'); }});",
            "image getter failed",
        ),
        (
            "image({type: 'image', get data() { throw new Error('MCP getter failed'); }});",
            "MCP getter failed",
        ),
        (
            "image({type: 'image', data: ''});",
            "image expected MCP image data",
        ),
        (
            "image({type: 'audio'});",
            r#"image only accepts MCP image blocks, got "audio""#,
        ),
    ] {
        let service = InProcessCodeModeSession::new();
        let response = execute(
            &service,
            ExecuteRequest {
                yield_time_ms: None,
                ..execute_request(source)
            },
        )
        .await;

        let RuntimeResponse::Result {
            error_text: Some(error_text),
            ..
        } = &response
        else {
            panic!("serialization unexpectedly succeeded: {response:?}");
        };
        assert!(
            error_text.contains(expected_error),
            "unexpected serialization error: {error_text}"
        );
        let error_text = error_text.clone();
        assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: Vec::new(),
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: Some(error_text),
            }
        );
    }
}

#[tokio::test]
async fn audio_helper_accepts_audio_url_object_and_raw_mcp_audio_block() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
audio({
  audio_url: "data:audio/mpeg;base64,YXVkaW8=",
});
audio({
  type: "audio",
  data: "YXVkaW8=",
  mimeType: "audio/wav",
});
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputAudio {
                    audio_url: "data:audio/mpeg;base64,YXVkaW8=".to_string(),
                },
                FunctionCallOutputContentItem::InputAudio {
                    audio_url: "data:audio/wav;base64,YXVkaW8=".to_string(),
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[path = "service_recovery_tests.rs"]
mod recovery_tests;

#[path = "service_audio_tests.rs"]
mod audio_tests;

#[tokio::test]
async fn audio_helper_rejects_non_data_urls() {
    for source in [
        r#"audio("https://example.com/audio.wav");"#,
        r#"audio({ audio_url: "file:///tmp/audio.wav" });"#,
    ] {
        let service = InProcessCodeModeSession::new();

        let response = execute(
            &service,
            ExecuteRequest {
                source: source.to_string(),
                yield_time_ms: None,
                ..execute_request("")
            },
        )
        .await;

        assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: Vec::new(),
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: Some(
                    "Tool call failed: invalid audio output. Pass a base64 data URI instead"
                        .to_string(),
                ),
            }
        );
    }
}

#[tokio::test]
async fn image_and_content_forward_the_same_raw_mcp_image() {
    let service = InProcessCodeModeSession::new();

    let response = execute(&service, ExecuteRequest {
                source: r#"
const block = {
  type: "image",
  data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
  mime_type: "image/png",
  _meta: { "codex/imageDetail": "original" },
};
image(block);
content(block);
"#
                .to_string(),
                yield_time_ms: None,
                ..execute_request("")
            })
        .await;

    assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: vec![FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==".to_string(),
                    detail: Some(crate::ImageDetail::Original),
                }; 2],
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: None,
            }
        );
}

#[tokio::test]
async fn media_helpers_preserve_legacy_mime_inputs_and_detail_overrides() {
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(
                r#"
image({type: "image", data: "YQ==", mimeType: "image/png", mime_type: "image/jpeg"});
audio({type: "audio", data: "YQ==", mimeType: 1, mime_type: "audio/wav"});
image({type: "image", data: "DaTa:image/png;base64,YQ==", mimeType: ""}, "LOW");
"#,
            )
        },
    )
    .await;
    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,YQ==".into(),
                    detail: Some(crate::DEFAULT_IMAGE_DETAIL),
                },
                FunctionCallOutputContentItem::InputAudio {
                    audio_url: "data:application/octet-stream;base64,YQ==".into(),
                },
                FunctionCallOutputContentItem::InputImage {
                    image_url: "DaTa:image/png;base64,YQ==".into(),
                    detail: Some(crate::ImageDetail::Low),
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn content_helper_forwards_mixed_mcp_blocks_in_order() {
    let link = serde_json::json!({
        "type": "resource_link", "name": "notes", "uri": "file:///notes",
    });
    let resource = serde_json::json!({
        "type": "resource", "resource": {"uri": "file:///notes", "text": "notes"},
    });
    let blob = serde_json::json!({
        "type": "resource", "resource": {"uri": "file:///sample", "blob": "YWJj"},
    });
    let blocks = serde_json::json!([
        {"type": "text", "text": "caption", "annotations": {"priority": 0.5}},
        {
            "type": "image",
            "data": "aW1hZ2U=",
            "mimeType": "image/png",
            "_meta": {"codex/imageDetail": "original"},
        },
        {"type": "audio", "data": "YXVkaW8=", "mimeType": "audio/mpeg"},
        link, resource, blob,
    ]);
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(&format!("content({blocks})"))
        },
    )
    .await;
    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputText {
                    text: "caption".into()
                },
                FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,aW1hZ2U=".into(),
                    detail: Some(crate::ImageDetail::Original),
                },
                FunctionCallOutputContentItem::InputAudio {
                    audio_url: "data:audio/mpeg;base64,YXVkaW8=".into(),
                },
                FunctionCallOutputContentItem::InputText {
                    text: link.to_string()
                },
                FunctionCallOutputContentItem::InputText {
                    text: resource.to_string()
                },
                FunctionCallOutputContentItem::InputText {
                    text: blob.to_string()
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn content_helper_consumes_iterables_in_order_and_closes_on_error() {
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(
                r#"
const block = (text) => ({type: "text", text});
content([]);
[block("single")].forEach(content);
content(new Set([block("set")]));

const failure = new Error("iterator failed");
function* generator() { yield block("generator"); throw failure; }
try { content(generator()); } catch (error) {
  if (error !== failure) throw error;
  text("caught iterator error");
}

let reads = 0;
const iterable = {
  get [Symbol.iterator]() {
    if (++reads !== 1) throw new Error("iterator getter read twice");
    return function () {
      if (this !== iterable) throw new Error("wrong iterator receiver");
      const items = [block("first"), {type: "image"}, block("past error")].values();
      return {
        next() { text("next"); return items.next(); },
        return() { text("closed"); return {}; },
      };
    };
  },
};
try { content(iterable); } catch (error) { text(error); }
"#,
            )
        },
    )
    .await;
    let expected = [
        "single",
        "set",
        "generator",
        "caught iterator error",
        "next",
        "first",
        "next",
        "closed",
        "content expects one MCP ContentBlock",
    ];
    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: expected
                .into_iter()
                .map(|text| FunctionCallOutputContentItem::InputText { text: text.into() })
                .collect(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn content_helper_rejects_invalid_blocks_and_encrypted_text_without_emitting_them() {
    let response = execute(
        &InProcessCodeModeSession::new(),
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(
                r#"
for (const block of [
  undefined, "", {content: []}, [[{type: "text", text: "nested"}]], ["text", "nested"],
  {type: "unknown"}, {type: "text", text: 1}, {type: "image"},
  {type: "resource", resource: {uri: "file:///notes"}}, {type: "resource_link"},
  {type: "text", text: "opaque", _meta: {"codex/encryptedContent": true}},
]) {
  try { content(block); } catch (error) {
    const expected = block?._meta?.["codex/encryptedContent"]
      ? "content cannot emit encrypted MCP text"
      : "content expects one MCP ContentBlock";
    if (error === expected) continue;
    throw error;
  }
  throw new Error("expected content to reject the block");
}
"#,
            )
        },
    )
    .await;
    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn generated_image_helper_appends_image_and_output_hint() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
generatedImage({
  image_url: "data:image/png;base64,AAA",
  output_hint: "generated image save hint",
});
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![
                FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,AAA".to_string(),
                    detail: Some(crate::DEFAULT_IMAGE_DETAIL),
                },
                FunctionCallOutputContentItem::InputText {
                    text: "generated image save hint".to_string(),
                },
            ],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn image_helper_second_arg_overrides_explicit_object_detail() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
image(
  {
    image_url: "data:image/png;base64,AAA",
    detail: "high",
  },
  "original",
);
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputImage {
                image_url: "data:image/png;base64,AAA".to_string(),
                detail: Some(crate::ImageDetail::Original),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn image_helper_second_arg_overrides_raw_mcp_image_detail() {
    let service = InProcessCodeModeSession::new();

    let response = execute(&service, ExecuteRequest {
                source: r#"
image(
  {
    type: "image",
    data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
    mimeType: "image/png",
    _meta: { "codex/imageDetail": "original" },
  },
  "high",
);
"#
                .to_string(),
                yield_time_ms: None,
                ..execute_request("")
            })
        .await;

    assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: vec![FunctionCallOutputContentItem::InputImage {
                    image_url: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==".to_string(),
                    detail: Some(crate::ImageDetail::High),
                }],
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: None,
            }
        );
}

#[tokio::test]
async fn image_helper_accepts_low_detail() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
image({
  image_url: "data:image/png;base64,AAA",
  detail: "low",
});
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: vec![FunctionCallOutputContentItem::InputImage {
                image_url: "data:image/png;base64,AAA".to_string(),
                detail: Some(crate::ImageDetail::Low),
            }],
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: None,
        }
    );
}

#[tokio::test]
async fn image_helpers_reject_remote_urls() {
    for image_url in [
        "http://example.com/image.jpg",
        "https://example.com/image.jpg",
    ] {
        for source in [
            format!("image({image_url:?});"),
            format!("generatedImage({{ image_url: {image_url:?} }});"),
        ] {
            let service = InProcessCodeModeSession::new();

            let response = execute(
                &service,
                ExecuteRequest {
                    source,
                    yield_time_ms: None,
                    ..execute_request("")
                },
            )
            .await;

            assert_eq!(
                    response,
                    RuntimeResponse::Result {
                        figure_usage: Default::default(),
                        code_mode_host_duration: None,
                        cell_id: cell_id("1"),
                        content_items: Vec::new(),
                        requested_cwd: None,
                        can_recover: false,
                        result_buffered_for: Duration::ZERO,
                        error_text: Some(
                            "Tool call failed: remote image URLs are not supported in tool outputs. Pass a base64 data URI instead".to_string(),
                        ),
                    }
                );
        }
    }
}

#[tokio::test]
async fn image_helpers_reject_invalid_image_outputs() {
    let image_url =
        "Error executing tool exec: Expected at least one message to convert to CallToolResult";
    for source in [
        format!("image({image_url:?}, \"original\");"),
        format!("generatedImage({{ image_url: {image_url:?} }});"),
    ] {
        let service = InProcessCodeModeSession::new();

        let response = execute(
            &service,
            ExecuteRequest {
                source,
                yield_time_ms: None,
                ..execute_request("")
            },
        )
        .await;

        assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: Vec::new(),
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: Some(
                    "Tool call failed: invalid image output. Pass a base64 data URI instead"
                        .to_string(),
                ),
            }
        );
    }
}

#[tokio::test]
async fn image_helper_rejects_unsupported_detail() {
    let service = InProcessCodeModeSession::new();

    let response = execute(
        &service,
        ExecuteRequest {
            source: r#"
image({
  image_url: "data:image/png;base64,AAA",
  detail: "medium",
});
"#
            .to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;

    assert_eq!(
        response,
        RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("1"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: Some("image detail must be one of: auto, low, high, original".to_string()),
        }
    );
}

#[tokio::test]
async fn image_helper_rejects_raw_mcp_result_container() {
    let service = InProcessCodeModeSession::new();

    let response = execute(&service, ExecuteRequest {
                source: r#"
image({
  content: [
    {
      type: "image",
      data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
      mimeType: "image/png",
      _meta: { "codex/imageDetail": "original" },
    },
  ],
  isError: false,
});
"#
                .to_string(),
                yield_time_ms: None,
                ..execute_request("")
            })
        .await;

    assert_eq!(
            response,
            RuntimeResponse::Result {
                figure_usage: Default::default(),
                code_mode_host_duration: None,
                cell_id: cell_id("1"),
                content_items: Vec::new(),
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                error_text: Some(
                    "image expects a non-empty image URL string, an object with image_url and optional detail, or a raw MCP image block".to_string(),
                ),
            }
        );
}

#[tokio::test]
async fn wait_reports_missing_cell_separately_from_runtime_results() {
    let service = InProcessCodeModeSession::new();

    let response = service
        .wait(
            WaitRequest {
                cell_id: cell_id("missing"),
                yield_time_ms: 1,
                max_output_tokens: None,
            },
            /*preempt*/ None,
        )
        .await
        .unwrap();

    assert_eq!(
        response,
        WaitOutcome::MissingCell(RuntimeResponse::Result {
            figure_usage: Default::default(),
            code_mode_host_duration: None,
            cell_id: cell_id("missing"),
            content_items: Vec::new(),
            requested_cwd: None,
            can_recover: false,
            result_buffered_for: Duration::ZERO,
            error_text: Some("exec cell missing not found".to_string()),
        })
    );
}

#[tokio::test]
async fn ui_binds_quoted_props_and_text_in_conditional_children_as_data() {
    let service = InProcessCodeModeSession::new();
    let script = r#"
        const day = 'Tue &amp; </Text><Badge>not markup</Badge>';
        const options = [{value:"rain",label:"Rainfall"}, {value:"how",label:"How it works"}];
        const figure = ui`const [tab,setTab]=useState("rain");
          <Stack>
            <Tabs value={tab} onChange={setTab} options={${options}}/>
            {tab==="rain" ? (
              <Stack>
                <Metrics><Metric label="Peak" value={${23}} detail="${day}"/></Metrics>
                <Button label="Open" onClick={{type:"open_file",path:"daily.csv"}}/>
              </Stack>
            ) : <Text>Day: ${day}</Text>}
            <Text>Été: ${day} #${23} uiSlot3</Text>
            <Badge title="uiSlot3">Note</Badge>
          </Stack>`;
        if (figure !== undefined) throw Error("ui must emit, not return a figure");
        try {
          ui`const [tab,setTab]=useState(${"rain"});
          <Tabs value={tab} onChange={setTab} options={${[{value:[],label:"Rainfall"}]}}/>`;
          throw Error("accepted invalid options");
        } catch (err) {
          if (!String(err).includes("Tabs.options[0]") || !String(err).includes("line 2")) throw err;
        }
    "#;
    let response = execute(
        &service,
        ExecuteRequest {
            yield_time_ms: None,
            ..execute_request(script)
        },
    )
    .await;
    let RuntimeResponse::Result {
        content_items,
        error_text,
        ..
    } = response
    else {
        panic!("expected a complete view: {response:?}");
    };
    assert_eq!(error_text, None);
    let [FunctionCallOutputContentItem::InputFigure { json }] = content_items.as_slice() else {
        panic!("expected a single view: {content_items:?}");
    };
    let data: JsonValue = serde_json::from_str(json).unwrap();
    let day = "Tue &amp; </Text><Badge>not markup</Badge>";
    let items = &data["nodes"][0]["children"];
    assert_eq!(
        items[0]["props"]["labels"],
        serde_json::json!(["Rainfall", "How it works"])
    );
    let arms = &items[1]["children"];
    assert_eq!(arms[0]["children"][0]["props"]["items"][0]["detail"], day);
    assert_eq!(
        arms[1]["children"][0]["props"]["value"],
        format!("Day: {day}")
    );
    assert_eq!(
        items[2]["children"][0]["props"]["value"],
        format!("Été: {day} #23 uiSlot3")
    );
    assert_eq!(items[3]["props"]["title"], "uiSlot3");
}

#[tokio::test]
async fn execute_freezes_interpolated_ui_data_and_tracks_usage() {
    let service = InProcessCodeModeSession::new();
    let script = r#"
        ui.help();
        ui.help("diagram");
        ui.help("nonexistent_kind");
        const data = [{name:'; </Text><Badge>injected</Badge>', change:30}];
        const spans = [{ start: 1, end: 5 }];
        ui`const rows = ${data}; <Table data={rows}/>
           <Cards>{rows.map(row => <Card title={row.name}><Text>{row.change}</Text></Card>)}</Cards>
           <Timeline title="Jobs"><Lane label="Tests" spans={${spans}}/></Timeline>`;
        data[0].name = "mutated";
        try { ui`<script/>`; } catch (_) {}
    "#;
    let response = execute(
        &service,
        ExecuteRequest {
            source: script.to_string(),
            yield_time_ms: None,
            ..execute_request("")
        },
    )
    .await;
    let RuntimeResponse::Result {
        error_text,
        content_items,
        figure_usage,
        ..
    } = response
    else {
        panic!("expected RuntimeResponse::Result, got {response:?}");
    };
    assert_eq!(error_text, None);
    let [FunctionCallOutputContentItem::InputFigure { json }] = content_items.as_slice() else {
        panic!("expected one frozen interface, got {content_items:?}");
    };
    let view: JsonValue = serde_json::from_str(json).unwrap();
    assert_eq!(view["type"], "ui");
    assert_eq!(view["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(view["nodes"][0]["kind"], "Table");
    assert_eq!(
        view["nodes"][0]["props"]["columns"],
        serde_json::json!(["name", "change"])
    );
    assert_eq!(view["nodes"][1]["children"][0]["kind"], "Repeat");
    assert_eq!(view["nodes"][2]["props"]["axis"]["max"], 5);
    assert_eq!(
        view["bindings"][0][1][0]["name"],
        "; </Text><Badge>injected</Badge>"
    );
    assert_eq!(
        figure_usage,
        codex_code_mode_protocol::CodeModeFigureUsage {
            invocations: ["Table", "Cards", "Card", "Text", "Timeline", "Lane"]
                .map(|kind| (format!("ui.{kind}"), 1))
                .into(),
            help_index: 1,
            help_by_type: 1,
            help_unknown: 1,
            valid: 1,
            rejected: 1,
            ..Default::default()
        }
    );
}

#[tokio::test]
async fn fs_call_yields_when_fs_pauses_cell_deadline_is_false() {
    struct BlockingFsDelegate {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl CodeModeSessionDelegate for BlockingFsDelegate {
        fn invoke_tool<'a>(
            &'a self,
            invocation: CodeModeNestedToolCall,
            _cancellation_token: CancellationToken,
        ) -> ToolInvocationFuture<'a> {
            let started = Arc::clone(&self.started);
            let release = Arc::clone(&self.release);
            Box::pin(async move {
                assert_eq!(
                    invocation.tool_name,
                    ToolName::namespaced("__mekugi_fs", "call")
                );
                started.notify_one();
                release.notified().await;
                Ok(CodeModeToolResult::from(serde_json::json!({})))
            })
        }

        fn notify<'a>(
            &'a self,
            _call_id: String,
            _cell_id: CellId,
            _text: String,
            _cancellation_token: CancellationToken,
        ) -> NotificationFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn cell_closed(&self, _cell_id: &CellId) {}
    }

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let session = InProcessCodeModeSession::new();
    let delegate = Arc::new(BlockingFsDelegate {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    });

    let started_cell = session
        .execute(
            ExecuteRequest {
                tool_call_id: "fs-no-pause".to_string(),
                enabled_tools: Vec::new(),
                source: r#"await fs.rm("/external/tmp", { recursive: true, force: true }); text("done");"#
                    .to_string(),
                yield_time_ms: Some(25),
                max_output_tokens: None,
                fs_pauses_cell_deadline: false,
            },
            delegate,
            None,
        )
        .await
        .expect("start cell");
    started.notified().await;
    let initial = started_cell.initial_response().await;
    let Ok(RuntimeResponse::Yielded { cell_id, .. }) = initial else {
        panic!(
            "expected RuntimeResponse::Yielded when fs_pauses_cell_deadline is false, got {initial:?}"
        );
    };

    release.notify_one();
    let final_response = session
        .wait(
            WaitRequest {
                cell_id,
                yield_time_ms: 5_000,
                max_output_tokens: None,
            },
            None,
        )
        .await;
    let Ok(WaitOutcome::LiveCell(RuntimeResponse::Result {
        error_text,
        content_items,
        ..
    })) = final_response
    else {
        panic!("expected RuntimeResponse::Result after release, got {final_response:?}");
    };
    assert_eq!(error_text, None);
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText {
            text: "done".to_string(),
        }]
    );
}
