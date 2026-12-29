//! Model coverage for subagents inheriting the first pending environment result.

use super::*;
use pretty_assertions::assert_eq;
use test_case::test_case;

const NEXT_TURN: &str = "child-next-turn-after-owner-change";
const FAILURE: &str = "owner could not prepare the subagent environment";

#[derive(Clone, Copy)]
enum PendingSpawnCase {
    Failure,
    FirstResultOnly,
    ChildConfiguredFirst,
}

#[test_case(PendingSpawnCase::FirstResultOnly; "v2_fresh_ignores_later_owner_update_across_turns")]
#[test_case(PendingSpawnCase::Failure; "v2_owner_failure")]
#[test_case(PendingSpawnCase::ChildConfiguredFirst; "v2_child_configuration_wins_over_late_owner_failure")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_inherits_first_pending_owner_configuration(case: PendingSpawnCase) -> Result<()> {
    let failed = matches!(case, PendingSpawnCase::Failure);
    let server = start_mock_server().await;
    let test = test_codex()
        .with_config(move |config| {
            config.project_doc_max_bytes = 0;
            for (feature, enabled) in [
                (Feature::DeferredExecutor, true),
                (Feature::Collab, true),
                (Feature::DeferMailboxPreemption, true),
                (Feature::EnableRequestCompression, false),
                (Feature::MultiAgentV2, true),
            ] {
                config
                    .features
                    .set_enabled(feature, enabled)
                    .expect("configure subagent feature");
            }
        })
        .build_with_auto_env(&server)
        .await?;
    let selection = test.executor_environment().selection().clone();
    let pending = TurnEnvironmentSelection {
        config: EnvironmentConfigState::Pending,
        ..selection.clone()
    };
    let root = test
        .thread_manager
        .start_thread(StartThreadOptions {
            environments: Some(vec![pending.clone().into_request()]),
            ..StartThreadOptions::new(test.config.clone())
        })
        .await?;
    let mut responses = vec![
        sse(vec![
            ev_function_call_with_namespace(
                "spawn",
                "collaboration",
                "spawn_agent",
                r#"{"task_name":"worker","message":"Report the workspace status.","fork_turns":"none"}"#,
            ),
            ev_completed("spawn"),
        ]),
        // The parent and worker can finish in either order.
        sse(vec![ev_completed("done-1")]),
        sse(vec![ev_completed("done-2")]),
    ];
    if matches!(case, PendingSpawnCase::FirstResultOnly) {
        responses.push(sse(vec![ev_completed("next-turn")]));
    }
    mount_sse_sequence(&server, responses).await;

    let mut created = test.thread_manager.subscribe_thread_created();
    let TurnInputSubmission::Started { .. } = root
        .thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Delegate a workspace status check.".into(),
            text_elements: Vec::new(),
        }]))
        .await?
    else {
        anyhow::bail!("expected the parent's turn to start");
    };
    let child_id = timeout(Duration::from_secs(10), created.recv()).await??;
    let child = test.thread_manager.get_thread(child_id).await?;
    assert_eq!(child.environment_selections().await, vec![pending.clone()]);

    let mut first = environment_config_for_selection(&test.config, &selection);
    if test.config.permissions.permission_profile() != &PermissionProfile::read_only() {
        first.permission_profile =
            PermissionProfileSnapshot::legacy(PermissionProfile::read_only());
    }
    if matches!(case, PendingSpawnCase::FirstResultOnly) {
        first.allow_login_shell = false;
    }
    let expected = TurnEnvironmentSelection {
        config: if failed {
            EnvironmentConfigState::Failed(FAILURE.to_string())
        } else {
            EnvironmentConfigState::Ready(first.clone())
        },
        ..selection
    };
    if matches!(case, PendingSpawnCase::ChildConfiguredFirst) {
        child.environment_ready(&pending, first.clone()).await?;
    }
    match case {
        PendingSpawnCase::Failure | PendingSpawnCase::ChildConfiguredFirst => {
            root.thread
                .environment_failed(&pending, FAILURE.to_string())
                .await?
        }
        PendingSpawnCase::FirstResultOnly => {
            root.thread
                .environment_ready(&pending, first.clone())
                .await?;
        }
    }
    tokio::join!(
        wait_for_event(&root.thread, |event| matches!(
            event,
            EventMsg::TurnComplete(_)
        )),
        wait_for_event(&child, |event| matches!(event, EventMsg::TurnComplete(_))),
    );
    timeout(Duration::from_secs(10), async {
        while child.environment_selections().await != [expected.clone()] {
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("child did not inherit the first environment result")?;

    if matches!(case, PendingSpawnCase::FirstResultOnly) {
        let mut later = first;
        later.allow_login_shell = true;
        root.thread
            .environment_ready(&pending, later.clone())
            .await?;
        assert_eq!(
            root.thread.environment_selections().await,
            vec![TurnEnvironmentSelection {
                config: EnvironmentConfigState::Ready(later),
                ..pending.clone()
            }]
        );
        child
            .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
                text: NEXT_TURN.into(),
                text_elements: Vec::new(),
            }]))
            .await?;
        wait_for_event(&child, |event| matches!(event, EventMsg::TurnComplete(_))).await;
        assert_eq!(child.environment_selections().await, vec![expected]);
    }
    Ok(())
}
