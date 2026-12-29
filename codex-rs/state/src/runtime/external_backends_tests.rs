use super::*;
use crate::SqliteConfig;
use crate::runtime::test_support::test_thread_metadata;
use crate::runtime::test_support::unique_temp_dir;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn external_backend_roundtrip_cursor_reset_and_cascade_delete() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let config = SqliteConfig::new_for_testing(home.as_path().abs());
    let db = StateRuntime::init(config, "test".into()).await?;

    let id = ThreadId::new();
    let mut meta = test_thread_metadata(&home, id, home.clone());
    meta.model_provider = "gemini-web".to_string();
    db.upsert_thread(&meta).await?;

    let initial = ThreadExternalBackend {
        thread_id: id,
        backend_kind: "gemini-web".to_string(),
        remote_session_id: None,
        remote_response_id: None,
        remote_choice_id: None,
        continuation_token: None,
        account_id: Some("acct-1".to_string()),
        pending_preload_json: Some(r#"{"instructions":"be concise"}"#.to_string()),
        backend_metadata_json: None,
        updated_at: 100,
    };
    db.upsert_thread_external_backend(&initial).await?;
    assert_eq!(db.get_thread_external_backend(id).await?, Some(initial));

    // Bind remote cursor after first turn; pending_preload_json clears.
    let updated = db
        .update_thread_external_remote_cursor(
            id,
            Some("c_remote_1"),
            Some("r_resp_1"),
            Some("rc_choice_1"),
            Some("cursor"),
            Some("acct-1"),
        )
        .await?;
    assert!(updated);
    let bound = db.get_thread_external_backend(id).await?.unwrap();
    assert_eq!(bound.remote_session_id.as_deref(), Some("c_remote_1"));
    assert_eq!(bound.remote_response_id.as_deref(), Some("r_resp_1"));
    assert_eq!(bound.remote_choice_id.as_deref(), Some("rc_choice_1"));
    assert_eq!(bound.continuation_token.as_deref(), Some("cursor"));
    assert_eq!(bound.pending_preload_json, None);

    // Context reset returns old remote_session_id, clears cursor, and stages rollover preload.
    let rollover = r#"{"instructions":"be concise","sources":["prev-summary"]}"#;
    let old_cid = db.reset_thread_external_session(id, Some(rollover)).await?;
    assert_eq!(old_cid.as_deref(), Some("c_remote_1"));

    let after_reset = db.get_thread_external_backend(id).await?.unwrap();
    assert_eq!(after_reset.remote_session_id, None);
    assert_eq!(after_reset.remote_response_id, None);
    assert_eq!(after_reset.remote_choice_id, None);
    assert_eq!(after_reset.continuation_token, None);
    assert_eq!(after_reset.pending_preload_json.as_deref(), Some(rollover));

    // Deleting the parent thread cascades to thread_external_backends.
    db.delete_thread(id).await?;
    assert_eq!(db.get_thread_external_backend(id).await?, None);

    db.close().await;
    Ok(())
}
