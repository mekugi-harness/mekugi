use crate::turn_timing::IncompleteReason;
use codex_direct_tool_timing::ToolBatchTiming;
use codex_direct_tool_timing::ToolTimingGuard;
use codex_features::Feature;
use codex_protocol::protocol::EventMsg;
use codex_utils_critical_path::CriticalPath;
use futures::FutureExt;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use crate::tools::handlers::PreparedPermissionRequest;
use codex_core_plugins::PluginCommandAttribution;
use codex_plugin::PluginId;
use codex_protocol::approvals::ExecApprovalKind;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionProfile;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use codex_protocol::request_user_input::RequestUserInputArgs;
use codex_protocol::request_user_input::RequestUserInputResponse;
use pretty_assertions::assert_eq;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::tests::make_session_and_context_with_rx;
use crate::session::step_context::StepContext;
use crate::state::ActiveTurn;

fn start_timing(
    turn: &mut Arc<super::turn_context::TurnContext>,
    enabled: bool,
) -> (Arc<ToolTimingGuard>, Instant) {
    Arc::make_mut(&mut Arc::get_mut(turn).expect("unique test turn").config)
        .features
        .set_enabled(Feature::CriticalPathTiming, enabled)
        .unwrap();
    let start = Instant::now();
    let owner = turn
        .turn_timing_state
        .direct_tool_timings
        .start_turn_direct_call(
            "call-1",
            &turn.sub_id,
            ToolBatchTiming::default(),
            start,
            Some(CriticalPath::default()),
        );
    (owner, start)
}

fn assert_user_wait(owner: &ToolTimingGuard, start: Instant, enabled: bool) {
    let completed = owner.finish().unwrap();
    let totals = completed.path.unwrap().durations(start, completed.ended_at);
    assert_eq!(totals.user_wait > Duration::ZERO, enabled);
}

async fn wait_until_held(pause_state: &mut watch::Receiver<bool>) {
    pause_state
        .wait_for(|paused| *paused)
        .await
        .expect("elicitation service should remain available");
}

async fn wait_until_released(pause_state: &mut watch::Receiver<bool>) {
    pause_state
        .wait_for(|paused| !*paused)
        .await
        .expect("elicitation service should remain available");
}

#[test_case::test_case(true, "call-1", false; "capture_on")]
#[test_case::test_case(false, "call-1", false; "capture_off")]
#[test_case::test_case(true, "network-prompt", false; "distinct_network_prompt_identity")]
#[test_case::test_case(false, "cancelled", true; "cancelled_before_claim")]
#[tokio::test]
async fn command_approval_holds_an_elicitation_until_response(
    capture: bool,
    prompt_id: &str,
    cancel: bool,
) {
    let (session, mut turn_context, events) = make_session_and_context_with_rx().await;
    let (timing, timing_start) = start_timing(&mut turn_context, capture);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let mut pause_state = session.subscribe_elicitation_pause_state();
    #[allow(deprecated)]
    let cwd = turn_context.cwd.clone();
    let plugin_attribution = PluginCommandAttribution {
        plugin_id: PluginId::parse("sample@openai-curated").expect("valid plugin id"),
        normalized_relative_path: "scripts/run.py".to_string(),
    };

    let request = tokio::spawn({
        let prompt_id = prompt_id.to_owned();
        let session = session.clone();
        let turn_context = turn_context.clone();
        async move {
            session
                .request_command_approval(
                    turn_context.as_ref(),
                    ExecApprovalKind::Command,
                    crate::guardian::GuardianReviewContext::from(turn_context.clone())
                        .model_context(),
                    prompt_id,
                    Some("call-1"),
                    /*approval_id*/ None,
                    /*environment_id*/ None,
                    vec!["echo".to_string()],
                    cwd.into(),
                    /*reason*/ None,
                    /*network_approval*/ None,
                    /*proposed_execpolicy_amendment*/ None,
                    /*additional_permissions*/ None,
                    /*available_decisions*/ None,
                    /*plugin_attribution_override*/ Some(plugin_attribution),
                )
                .await
        }
    });

    let event = events.recv().await.expect("approval event");
    let codex_protocol::protocol::EventMsg::ExecApprovalRequest(event) = event.msg else {
        panic!("expected command approval event");
    };
    assert_eq!(event.plugin_id.as_deref(), Some("sample@openai-curated"));
    assert_eq!(event.script_path.as_deref(), Some("scripts/run.py"));
    wait_until_held(&mut pause_state).await;
    let timeouts = session.services.elicitations.command_timeouts.subscribe();
    assert!(*timeouts.borrow());
    if cancel {
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(!*timeouts.borrow());
        assert!(!*pause_state.borrow());
        return;
    }
    let (pending, _) = session
        .take_pending_approval(prompt_id, None)
        .await
        .expect("pending command");
    // Simulate persistence after claiming the decision but before the waiter receives it.
    assert!(!*timeouts.borrow());
    assert!(*pause_state.borrow());
    pending
        .sender
        .send(ReviewDecision::Approved)
        .expect("live request");
    request.await.expect("approval task");
    wait_until_released(&mut pause_state).await;
    assert_user_wait(&timing, timing_start, capture);
}

#[test_case::test_case(true; "capture_on")]
#[test_case::test_case(false; "capture_off")]
#[tokio::test]
async fn permission_request_holds_an_elicitation_until_response(capture: bool) {
    let (session, mut turn_context, events) = make_session_and_context_with_rx().await;
    let (timing, timing_start) = start_timing(&mut turn_context, capture);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let mut pause_state = session.subscribe_elicitation_pause_state();

    let request = tokio::spawn({
        let session = session.clone();
        let turn_context = turn_context.clone();
        async move {
            let environment = turn_context
                .initial_environments
                .primary()
                .expect("primary environment")
                .selection();
            session
                .request_permissions_for_environment(
                    &StepContext::for_test(Arc::clone(&turn_context)),
                    "call-1".to_string(),
                    PreparedPermissionRequest {
                        environment_id: environment.environment_id,
                        reason: None,
                        permissions: RequestPermissionProfile::default(),
                    },
                    CancellationToken::new(),
                )
                .await
        }
    });

    events.recv().await.expect("permission request event");
    wait_until_held(&mut pause_state).await;
    session
        .notify_request_permissions_response(
            "call-1",
            RequestPermissionsResponse {
                permissions: RequestPermissionProfile::default(),
                scope: PermissionGrantScope::Turn,
                strict_auto_review: false,
            },
        )
        .await;
    request.await.expect("permission request task");
    wait_until_released(&mut pause_state).await;
    assert_user_wait(&timing, timing_start, capture);
}

#[test_case::test_case(true, true, false; "blocking")]
#[test_case::test_case(true, false, false; "nonblocking_ui_label")]
#[test_case::test_case(true, true, true; "cancelled")]
#[test_case::test_case(false, true, false; "capture_off")]
#[tokio::test]
async fn request_user_input_holds_an_elicitation_until_response(
    capture: bool,
    blocking: bool,
    cancel: bool,
) {
    let (session, mut turn_context, events) = make_session_and_context_with_rx().await;
    let (timing, timing_start) = start_timing(&mut turn_context, capture);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let mut pause_state = session.subscribe_elicitation_pause_state();

    let request = tokio::spawn({
        let session = session.clone();
        let turn_context = turn_context.clone();
        async move {
            session
                .request_user_input(
                    turn_context.as_ref(),
                    "call-1".to_string(),
                    RequestUserInputArgs {
                        questions: Vec::new(),
                        is_blocking: blocking,
                        auto_resolution_ms: None,
                    },
                )
                .await
        }
    });

    events.recv().await.expect("request user input event");
    wait_until_held(&mut pause_state).await;

    if cancel {
        request.abort();
        assert!(matches!(request.await, Err(error) if error.is_cancelled()));
        wait_until_released(&mut pause_state).await;
        assert_user_wait(&timing, timing_start, capture);
        return;
    }
    let response = RequestUserInputResponse {
        answers: Vec::new(),
    };
    session
        .notify_user_input_response(&turn_context.sub_id, response)
        .await;

    request.await.expect("request user input task");
    wait_until_released(&mut pause_state).await;
    assert_user_wait(&timing, timing_start, capture);
}

#[test_case::test_case(true; "enabled_unowned_wait_is_incomplete")]
#[test_case::test_case(false; "disabled_unowned_wait_is_unchanged")]
#[tokio::test]
async fn unowned_human_wait_does_not_claim_a_complete_path(capture: bool) {
    let (session, mut turn_context, _rx) = make_session_and_context_with_rx().await;
    let (_tool_timing, _) = start_timing(&mut turn_context, capture);
    turn_context.turn_timing_state.enable_critical_path();
    turn_context
        .turn_timing_state
        .mark_turn_started(Instant::now())
        .await;
    assert!(
        turn_context
            .turn_timing_state
            .snapshot_path(Instant::now())
            .is_some()
    );
    assert!(
        session
            .user_wait_timing_owner(&turn_context, Some("unknown-call"))
            .is_none()
    );
    assert!(
        session
            .start_user_wait_timing(&turn_context, /*owner*/ None)
            .is_none()
    );
    assert_eq!(
        turn_context
            .turn_timing_state
            .snapshot_path(Instant::now())
            .is_none(),
        capture
    );
    assert_eq!(
        turn_context.turn_timing_state.incomplete_reasons().first(),
        capture.then_some(&IncompleteReason::UnattributedUserWait)
    );
}

#[test_case::test_case(true; "withdraw first")]
#[test_case::test_case(false; "reverse order")]
#[tokio::test]
async fn overlapping_questions_have_independent_callbacks(withdraw: bool) {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let (thread, submissions) = super::tests::make_thread_for_session(
        Arc::clone(&session),
        &turn,
        events.clone(),
        super::SessionSource::Exec,
    )
    .await;
    let thread = Arc::new(thread);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let ask = || {
        session.request_user_input(
            &turn,
            "same".into(),
            RequestUserInputArgs {
                questions: vec![],
                is_blocking: true,
                auto_resolution_ms: None,
            },
        )
    };
    let mut first = Box::pin(ask());
    let event = tokio::select! {
        _ = &mut first => panic!("completed before reply"),
        event = events.recv() => event.unwrap(),
    };
    let EventMsg::RequestUserInput(old) = event.msg else {
        panic!("expected question")
    };
    let reply = thread.question_reply(&old).await.unwrap();
    assert!(thread.question_reply(&old).await.is_none());
    let mut second = Box::pin(ask());
    let event = tokio::select! {
        _ = &mut second => panic!("completed before reply"),
        event = events.recv() => event.unwrap(),
    };
    let EventMsg::RequestUserInput(new) = event.msg else {
        panic!("expected question")
    };
    let current = thread.question_reply(&new).await.unwrap();
    // A turn-only answer cannot steal a live host callback.
    session
        .notify_user_input_response(
            &turn.sub_id,
            RequestUserInputResponse {
                answers: Vec::new(),
            },
        )
        .await;
    assert!(futures::poll!(&mut first).is_pending());
    assert!(futures::poll!(&mut second).is_pending());
    if !withdraw {
        current
            .send(RequestUserInputResponse {
                answers: Vec::new(),
            })
            .await
            .unwrap();
        let super::SubmissionOp::Answer(answer) = submissions.recv().await.unwrap().op else {
            panic!("expected second reply")
        };
        answer.dispatch(&session).await;
        assert!(second.await.is_some());
        assert!(futures::poll!(&mut first).is_pending());
        reply
            .send(RequestUserInputResponse {
                answers: Vec::new(),
            })
            .await
            .unwrap();
        let super::SubmissionOp::Answer(answer) = submissions.recv().await.unwrap().op else {
            panic!("expected first reply")
        };
        answer.dispatch(&session).await;
        assert!(first.await.is_some());
        return;
    }
    drop(first);
    assert_eq!(reply.closed().now_or_never(), Some(()));
    assert!(current.closed().now_or_never().is_none());

    // A racing late answer cannot take the new wait, even with identical IDs.
    reply
        .send(RequestUserInputResponse {
            answers: Vec::new(),
        })
        .await
        .unwrap();
    let super::SubmissionOp::Answer(answer) = submissions.recv().await.unwrap().op else {
        panic!("expected reply")
    };
    answer.dispatch(&session).await;
    assert!(futures::poll!(&mut second).is_pending());
    drop(current);
    assert!(matches!(second.now_or_never(), Some(None)));
}

fn test_profile() -> RequestPermissionProfile {
    RequestPermissionProfile {
        network: Some(codex_protocol::models::NetworkPermissions {
            enabled: Some(true),
        }),
        ..RequestPermissionProfile::default()
    }
}

fn ask() -> PreparedPermissionRequest {
    PreparedPermissionRequest {
        environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_owned(),
        reason: None,
        permissions: test_profile(),
    }
}

enum FirstAction {
    DropWaiter,
    CancelTool,
    AcceptReply,
}

#[test_case::test_case(FirstAction::DropWaiter; "drop before reply")]
#[test_case::test_case(FirstAction::CancelTool; "cancel before the tool polls again")]
#[test_case::test_case(FirstAction::AcceptReply; "accept before drop")]
#[tokio::test]
async fn permission_grant_commits_when_core_accepts_the_reply(first: FirstAction) {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    let (thread, submissions) = super::tests::make_thread_for_session(
        Arc::clone(&session),
        &turn,
        events.clone(),
        super::SessionSource::Exec,
    )
    .await;
    let thread = Arc::new(thread);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let step = StepContext::for_test(Arc::clone(&turn));
    let cancel = CancellationToken::new();
    let request_permissions = async |cancel| {
        let mut request = Box::pin(session.request_permissions_for_environment(
            &step,
            "same".into(),
            ask(),
            cancel,
        ));
        let event = tokio::select! {
            _ = &mut request => panic!("completed before reply"),
            event = events.recv() => event.unwrap(),
        };
        let EventMsg::RequestPermissions(prompt) = event.msg else {
            panic!("expected permission request")
        };
        (request, thread.permissions_reply(&prompt).await.unwrap())
    };
    let (request, reply) = request_permissions(cancel.clone()).await;
    reply
        .send(RequestPermissionsResponse {
            permissions: test_profile(),
            scope: PermissionGrantScope::Turn,
            strict_auto_review: false,
        })
        .await
        .unwrap();
    let super::SubmissionOp::Answer(answer) = submissions.recv().await.unwrap().op else {
        panic!("expected reply")
    };
    match first {
        FirstAction::DropWaiter => {
            drop(request);
            // Reuse the call ID before Core dispatches the old grant.
            let (mut replacement, reply) = request_permissions(CancellationToken::new()).await;
            answer.dispatch(&session).await;
            assert!(reply.closed().now_or_never().is_none());
            assert!(futures::poll!(&mut replacement).is_pending());
        }
        FirstAction::CancelTool => {
            cancel.cancel();
            answer.dispatch(&session).await;
            assert_eq!(request.await, None);
        }
        FirstAction::AcceptReply => {
            answer.dispatch(&session).await;
            drop(request);
        }
    }
    let observed = turn.granted_permissions(codex_exec_server::LOCAL_ENVIRONMENT_ID);
    assert_eq!(
        observed,
        matches!(first, FirstAction::AcceptReply).then(|| test_profile().into())
    );
}

#[test_case::test_case(true; "withdrawn request")]
#[test_case::test_case(false; "finishing turn")]
#[tokio::test]
async fn invalid_permission_paths_preserve_the_turn_reservation(withdrawn: bool) {
    let (session, turn, events) = make_session_and_context_with_rx().await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let step = StepContext::for_test(Arc::clone(&turn));
    let mut request = Box::pin(session.request_permissions_for_environment(
        &step,
        "same".into(),
        ask(),
        CancellationToken::new(),
    ));
    let event = tokio::select! {
        _ = &mut request => panic!("completed before reply"),
        event = events.recv() => event.unwrap(),
    };
    let EventMsg::RequestPermissions(prompt) = event.msg else {
        panic!("expected permission request")
    };
    let old = {
        let mut active = session.active_turn.lock().await;
        if withdrawn {
            active.replace(ActiveTurn::default())
        } else {
            active.as_mut().unwrap().finishing = Some(CancellationToken::new());
            None
        }
    };
    session
        .reject_permission_paths(prompt.reply_id.unwrap(), "invalid path".into())
        .await;
    assert!(session.active_turn.lock().await.is_some());
    if let Some(old) = old {
        assert!(events.try_recv().is_err());
        assert!(futures::poll!(&mut request).is_pending());
        session.input_queue.clear_pending(&old).await;
    } else {
        let event = events.try_recv().expect("live permission warning");
        assert_eq!(event.id, turn.sub_id);
        assert!(
            matches!(event.msg, EventMsg::Warning(warning) if warning.message == "invalid path")
        );
    }
    assert_eq!(request.now_or_never(), Some(None));
}
