//! Checkpoint replay preserves retained evidence across migration and independent review rollback.
//! A retired managed opt-out cannot disable capture or later checkpoint promotion.

use codex_protocol::protocol::TurnEnvironmentSelection;
use std::sync::Arc;

use anyhow::Result;
use codex_core::CodexThread;
use codex_core::StartThreadOptions;
use codex_features::Feature;
use codex_history::CodexHarnessMetadata;
use codex_history::InitialHistory;
use codex_history::ResponseItemEnvelope;
use codex_history::ResumedHistory;
use codex_history::RolloutItem;
use codex_login::CodexAuth;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_protocol::protocol::ThreadRolledBackEvent;
use codex_thread_store::LoadThreadHistoryParams;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;
use serde_json::json;

async fn finish_turn(thread: &CodexThread) {
    wait_for_event_match(thread, |event| match event {
        EventMsg::TurnComplete(_) => Some(()),
        EventMsg::Error(error) => panic!("unexpected turn error: {error:?}"),
        _ => None,
    })
    .await;
}

async fn saved_history(test: &TestCodex, thread: &CodexThread) -> Result<Vec<RolloutItem>> {
    thread.flush_rollout().await?;
    Ok(test
        .thread_store
        .load_latest_model_context(LoadThreadHistoryParams {
            thread_id: thread.startup_metadata().thread_id,
            include_archived: false,
        })
        .await?
        .items)
}

pub(super) async fn resume(
    test: &TestCodex,
    thread: &CodexThread,
    history: Vec<RolloutItem>,
) -> Result<Arc<CodexThread>> {
    let thread_id = thread.startup_metadata().thread_id;
    let environments = thread.environment_selections().await;
    let model = thread.config_snapshot().await.model;
    thread.shutdown_and_wait().await?;
    test.thread_manager.remove_thread(&thread_id).await;
    let mut config = test.config.clone();
    config.model = Some(model);

    Ok(test
        .thread_manager
        .start_thread(StartThreadOptions {
            environments: Some(
                environments
                    .into_iter()
                    .map(TurnEnvironmentSelection::into_request)
                    .collect(),
            ),
            initial_history: InitialHistory::Resumed(ResumedHistory {
                history_revision: None,
                conversation_id: thread_id,
                history: Arc::new(history),
                rollout_path: None,
            }),
            ..StartThreadOptions::new(config)
        })
        .await?
        .thread)
}

#[test_case::test_case("local")]
#[test_case::test_case("remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_history_resume_filters_rolled_back_sources(compaction: &str) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let local = compaction == "local";
    let test = test_codex()
        .with_history_mode(ThreadHistoryMode::Paginated)
        .with_auth(CodexAuth::create_dummy_chatgpt_auth_for_testing())
        .with_config(move |config| {
            config
                .features
                .disable(Feature::TokenBudget)
                .expect("use summary compaction");
            if local {
                config.model_provider.name = "Local compaction test".to_owned();
            }
        })
        .build_with_auto_env(&server)
        .await?;
    // The assistant source was accepted after the queued input but persisted before it.
    let history = [
        ("user", "Staging only.", 0),
        ("assistant", "Deploy staging?", 2),
        ("user", "Also run tests.", 1),
    ].map(|(role, text, order)| Ok(RolloutItem::ResponseItem(ResponseItemEnvelope {
        item: serde_json::from_value(json!({
            "type": "message", "id": format!("msg_{order}"), "role": role,
            "content": [{"type": if role == "user" { "input_text" } else { "output_text" }, "text": text}]
        }))?,
        metadata: Some(CodexHarnessMetadata { user_input_order: Some(order), ..Default::default() }),
    }))).into_iter().collect::<Result<Vec<_>>>()?;
    let RolloutItem::ResponseItem(original) = &history[0] else {
        unreachable!()
    };
    let original = original.item.clone();
    test.codex.ensure_rollout_materialized().await;
    test.codex.append_rollout_items(&history).await?;
    let thread = resume(&test, &test.codex, history).await?;
    let summary = if local {
        responses::ev_assistant_message("summary", "Synthetic parent summary")
    } else {
        json!({"type": "response.output_item.done", "item": {
            "type": "compaction", "id": "checkpoint", "encrypted_content": "Synthetic parent summary"
        }})
    };
    let mock = responses::mount_sse_once(
        &server,
        responses::sse(vec![summary, responses::ev_completed("compacted")]),
    )
    .await;
    thread.submit(Op::Compact { reload: None }).await?;
    finish_turn(&thread).await;
    mock.single_request();
    let snapshot = thread.conversation_history_snapshot().await;
    assert!(
        !serde_json::to_string(&snapshot.review_items().collect::<Vec<_>>())?
            .contains("Synthetic parent summary")
    );
    // Paginated replay starts at the compacted window, where the queued assistant
    // source is gone. Its ordering must survive in the separate Guardian checkpoint.
    let mut history = saved_history(&test, &thread).await?;
    let rollback = RolloutItem::EventMsg(EventMsg::ThreadRolledBack(ThreadRolledBackEvent {
        num_turns: 1,
    }));
    thread
        .append_rollout_items(std::slice::from_ref(&rollback))
        .await?;
    history.push(rollback);
    let thread = resume(&test, &thread, history).await?;
    let snapshot = thread.conversation_history_snapshot().await;
    assert_eq!(
        snapshot.review_items().cloned().collect::<Vec<_>>(),
        vec![original]
    );
    thread.shutdown_and_wait().await?;
    Ok(())
}
