use super::*;
use crate::realtime_history::RealtimeHistoryState;
use crate::realtime_history::handoff::PreparedRealtimeInput;
use crate::session::UserInputMetadata;
use crate::session::tests::attach_thread_persistence;
use crate::session::tests::make_session_and_context;
use codex_protocol::ResponseItemId;
use codex_protocol::protocol::RealtimeConversationStartedEvent;
use codex_protocol::protocol::RealtimeConversationVersion;
use codex_protocol::protocol::RealtimeHandoffRequested;
use futures::FutureExt;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tracing_subscriber::prelude::*;

fn reserve_realtime_handoff(session: &mut Session) -> PreparedRealtimeInput {
    let mut history = RealtimeHistoryState::default();
    history.frame_enrollment = Some(true);
    history.observe(&EventMsg::RealtimeConversationStarted(
        RealtimeConversationStartedEvent {
            realtime_session_id: Some("call".to_string()),
            version: RealtimeConversationVersion::V2,
        },
    ));
    let handoff = history
        .prepare_handoff(&RealtimeHandoffRequested {
            handoff_id: "handoff".to_string(),
            item_id: "item".to_string(),
            input_transcript: "voice prompt".to_string(),
            active_transcript: Vec::new(),
        })
        .unwrap();
    assert!(history.reserve_handoff(handoff.id));
    session.realtime_history = Some(tokio::sync::Mutex::new(history));
    handoff
}

#[tokio::test]
#[expect(
    clippy::await_holding_invalid_type,
    reason = "Record the input under the session lock, then block acceptance on realtime history."
)]
async fn cancelling_handoff_after_seal_requires_recovery() {
    let (mut session, turn) = make_session_and_context().await;
    attach_thread_persistence(&mut session).await;
    let handoff = reserve_realtime_handoff(&mut session);
    let mut item =
        session.response_item_from_user_input(&[ResolvedUserInput::text(handoff.input.clone())]);
    item.set_id(Some(ResponseItemId::for_admitted_user_input(handoff.id)));
    item.set_turn_id_if_missing(&turn.sub_id);

    let (envelope, guard) = session
        .record_realtime_handoff_input(
            &mut *session.state.lock().await,
            &turn.sub_id,
            item.into(),
            &handoff,
            /*settings_event*/ None,
            turn.model_info().truncation_policy.into(),
        )
        .await
        .unwrap();

    // Cancel while acceptance is waiting to record the committed handoff ID.
    let _history = session.realtime_history.as_ref().unwrap().lock().await;
    let finish = session.finish_realtime_handoff(&handoff, &envelope, guard);
    assert!(finish.now_or_never().is_none());
    assert!(session.turn_starts_closed());
}

#[tokio::test]
async fn failed_realtime_receipt_preserves_sibling_input_before_sampling() {
    // The fixture has no live thread, so committing a reserved handoff fails.
    let (mut session, turn_context) = make_session_and_context().await;
    let handoff = reserve_realtime_handoff(&mut session);
    let sibling_id = uuid::Uuid::now_v7();
    let input = |text, id, realtime_handoff_id| TurnInput::UserInput {
        content: vec![ResolvedUserInput::text(text)],
        client_id: None,
        metadata: UserInputMetadata {
            response_item_uuid: Some(id),
            realtime_handoff_id,
            ..Default::default()
        },
    };
    let session = Arc::new(session);
    let error = run_turn(
        Arc::clone(&session),
        Arc::new(turn_context),
        vec![
            input(handoff.input, handoff.id, Some(handoff.id)),
            input(
                "typed sibling".to_string(),
                sibling_id,
                /*realtime_handoff_id*/ None,
            ),
        ],
        &mut McpStartupRequirements::default(),
        /*prewarmed_client_session*/ None,
        CancellationToken::new(),
    )
    .await
    .expect_err("a turn with an unconfirmed handoff must fail before sampling");
    assert!(error.to_string().contains("accept realtime handoff"));

    let sibling = ResponseItemId::for_admitted_user_input(sibling_id);
    let voice = ResponseItemId::for_admitted_user_input(handoff.id);
    let history = session.clone_history().await;
    let recorded: Vec<_> = history
        .raw_items()
        .filter_map(ResponseItem::id)
        .filter(|id| *id == &sibling || *id == &voice)
        .collect();
    assert_eq!(recorded, vec![&sibling]);
}

#[test]
fn post_sampling_token_estimate_is_disabled_by_always_on_sinks() {
    let subscriber = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(codex_state::log_db::default_filter()));

    static METADATA: tracing::Metadata<'static> = tracing::metadata! {
        name: "post sampling token estimate filter probe",
        target: POST_SAMPLING_TOKEN_ESTIMATE_TARGET,
        level: tracing::Level::TRACE,
        fields: &["turn_id", "estimated_token_count", "message"],
        callsite: &CALLSITE,
        kind: tracing::metadata::Kind::EVENT.hint(),
    };
    static CALLSITE: tracing::callsite::DefaultCallsite =
        tracing::callsite::DefaultCallsite::new(&METADATA);

    assert!(tracing::Subscriber::register_callsite(&subscriber, &METADATA).is_never());
}

#[test]
fn realtime_user_verification_notice_excludes_request_payload() {
    let event = EventMsg::ElicitationRequest(codex_protocol::approvals::ElicitationRequestEvent {
        turn_id: None,
        server_name: "private-server-name".to_string(),
        environment_id: None,
        id: codex_protocol::mcp::RequestId::String("private-request-id".to_string()),
        request: codex_protocol::approvals::ElicitationRequest::UserVerification {
            meta: None,
            title: "private-title".to_string(),
            description: "private-description".to_string(),
            challenge: "private-challenge".to_string(),
        },
    });
    assert_eq!(
        realtime_text_for_event(&event),
        Some(RealtimeEventText::Handoff(
            "<user_verification_notice>User verification is required. Please respond in the app.</user_verification_notice>".to_string(),
            None,
        )),
    );
}
