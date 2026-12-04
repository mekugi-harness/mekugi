use super::*;
use crate::session::tests::make_session_and_context_with_auth_config_home_and_rx;
use crate::state::ActiveTurn;
use codex_config::Constrained;
use codex_features::Feature;
use codex_login::CodexAuth;
use codex_protocol::models::PermissionProfile;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::GranularApprovalConfig;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use pretty_assertions::assert_eq;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    FullAccess,
    WorkspaceNever,
    GranularNoEscalation,
    Automatic,
    User,
}

#[test_case::test_case(Mode::FullAccess, true, None; "full access still reviews")]
#[test_case::test_case(Mode::FullAccess, false, None; "full access honors rejection")]
#[test_case::test_case(Mode::WorkspaceNever, true, None; "workspace never allows only after review")]
#[test_case::test_case(Mode::WorkspaceNever, false, None; "workspace never honors rejection")]
#[test_case::test_case(Mode::GranularNoEscalation, true, Some(ReviewDecision::Approved); "granular confirms without granting permissions")]
#[test_case::test_case(Mode::Automatic, true, None; "auto review permits removal")]
#[test_case::test_case(Mode::User, false, None; "rejection never escalates")]
#[test_case::test_case(Mode::User, true, Some(ReviewDecision::Approved); "user permits once")]
#[test_case::test_case(Mode::User, true, Some(ReviewDecision::user_denied("no")); "user rejects")]
#[test_case::test_case(Mode::User, true, Some(ReviewDecision::ApprovedForSession); "no reusable permission")]
#[tokio::test]
async fn external_tree_requires_review(mode: Mode, pass: bool, user: Option<ReviewDecision>) {
    let server = start_mock_server().await;
    let verdict = if pass {
        r#"{"risk_level":"low","user_authorization":"high","outcome":"allow","rationale":"Authorized tree removal."}"#
    } else {
        r#"{"risk_level":"high","user_authorization":"low","outcome":"deny","rationale":"Unauthorized tree removal."}"#
    };
    let requests = mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("guardian", verdict),
            ev_completed("review"),
        ]),
    )
    .await;
    let codex_home = tempfile::tempdir().expect("create test Codex home");
    std::fs::create_dir(codex_home.path().join(crate::rollout::SESSIONS_SUBDIR))
        .expect("create session storage for the reviewer");
    let (session, turn, events) = make_session_and_context_with_auth_config_home_and_rx(
        CodexAuth::from_api_key("test"),
        Vec::new(),
        codex_home.path(),
        |config| {
            if mode == Mode::Automatic {
                config.approvals_reviewer = ApprovalsReviewer::AutoReview;
            } else {
                assert_eq!(config.approvals_reviewer, ApprovalsReviewer::User);
            }
            let policy = match mode {
                Mode::WorkspaceNever | Mode::FullAccess => AskForApproval::Never,
                Mode::GranularNoEscalation => AskForApproval::Granular(GranularApprovalConfig {
                    sandbox_approval: false,
                    rules: false,
                    skill_approval: false,
                    request_permissions: false,
                    mcp_elicitations: false,
                }),
                Mode::User | Mode::Automatic => AskForApproval::OnRequest,
            };
            config.permissions.approval_policy = Constrained::allow_any(policy);
            let profile = match mode {
                Mode::FullAccess => PermissionProfile::Disabled,
                _ => PermissionProfile::workspace_write(),
            };
            config.permissions.set_permission_profile(profile).unwrap();
            config.model_provider.base_url = Some(format!("{}/v1", server.uri()));
            config.model_provider.supports_websockets = false;
            config.features.enable(Feature::GuardianApproval).unwrap();
        },
    )
    .await;
    let step = StepContext::for_test(turn);
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let cancellation = CancellationToken::new();
    let path = "/external/owned tree";
    let allowed = pass
        && user
            .as_ref()
            .is_none_or(|decision| *decision == ReviewDecision::Approved);
    let decision = tokio::time::timeout(Duration::from_secs(15), async {
        let review = approve_external_tree(&session, &step, "remove-item", path, &cancellation);
        tokio::pin!(review);
        let mut user = user;
        loop {
            tokio::select! {
                result = &mut review => {
                    assert!(user.is_none(), "user approval was skipped");
                    break result;
                }
                event = events.recv() => {
                    if let EventMsg::ApplyPatchApprovalRequest(request) = event.unwrap().msg {
                        assert_eq!(request.reason.as_deref(), Some("Recursively remove \"/external/owned tree\" and its contents?"));
                        assert_eq!(request.grant_root, None);
                        session.notify_approval(&request.call_id, user.take().expect("unexpected user prompt")).await;
                    }
                }
            }
        }
    }).await.expect("directory removal review must complete");
    assert_eq!(decision.is_ok(), allowed, "{decision:?}");
    let request = requests.single_request();
    assert!(request.body_contains_text("fs.rm"));
    assert!(request.body_contains_text(path));
}

#[tokio::test]
async fn cancelling_removal_withdraws_its_user_prompt() {
    let (session, turn, events) = crate::session::tests::make_session_and_context_with_rx().await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let cancellation = CancellationToken::new();
    let (decision, id) = tokio::join!(
        session.request_file_change_approval(
            &turn,
            "remove",
            "Remove this tree?".into(),
            &cancellation
        ),
        async {
            let EventMsg::ApplyPatchApprovalRequest(request) = events.recv().await.unwrap().msg
            else {
                panic!("expected file change prompt");
            };
            cancellation.cancel();
            request.call_id
        }
    );
    assert_eq!(decision, ReviewDecision::Abort);
    assert!(
        matches!(events.recv().await.unwrap().msg, EventMsg::ApprovalPromptResolved { approval_id } if approval_id == id)
    );
}

#[tokio::test]
async fn unavailable_reviewer_cannot_fall_back_to_user_approval() {
    let (session, turn, events) = crate::session::tests::make_session_and_context_with_rx().await;
    session
        .services
        .thread_extension_data
        .remove::<crate::guardian::GuardianReviewSessionManager>();
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let step = StepContext::for_test(turn);
    let cancellation = CancellationToken::new();
    let review = approve_external_tree(&session, &step, "remove", "/external/tree", &cancellation);
    let result = tokio::time::timeout(Duration::from_secs(10), review)
        .await
        .expect("missing reviewer must reject without waiting for a user");
    assert!(result.is_err());
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event.msg, EventMsg::ApplyPatchApprovalRequest(_)));
    }
}
