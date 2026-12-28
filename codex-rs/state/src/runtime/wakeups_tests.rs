use super::*;
use crate::SqliteConfig;
use crate::runtime::test_support::test_thread_metadata;
use crate::runtime::test_support::unique_temp_dir;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn wakeups_survive_restart_and_only_the_current_claim_can_retire_them() -> anyhow::Result<()>
{
    let home = unique_temp_dir();
    let config = SqliteConfig::new_for_testing(home.as_path().abs());
    let db = StateRuntime::init(config.clone(), "test".into()).await?;
    let id = ThreadId::new();
    db.upsert_thread(&test_thread_metadata(&home, id, home.clone()))
        .await?;
    assert!(db.schedule_wakeup(id, 10, None, "").await.is_err());
    let mut changes = db.subscribe_wakeups();
    let key = db.schedule_wakeup(id, 10, Some("SSD"), "scope").await?;
    changes.changed().await?;
    assert!(db.claim_wakeup(9).await?.is_none());
    db.close().await;
    let db = StateRuntime::init(config, "test".into()).await?;
    let now = chrono::Utc::now().timestamp_millis();
    let first = db.claim_wakeup(now).await?.unwrap();
    assert_eq!(db.wakeup_thread_to_prepare(first.ready_ms).await?, None);
    assert_eq!(
        (&first.id, first.thread_id, first.reason.as_deref()),
        (&key, id, Some("SSD"))
    );
    assert!(db.claim_wakeup(now).await?.is_none());
    let second = db.claim_wakeup(first.ready_ms).await?.unwrap();
    assert!(!db.admit_wakeup(&first).await?);
    db.defer_wakeup(&first, now).await?;
    assert_eq!(db.next_wakeup_ms().await?, Some(second.ready_ms));
    let (left, right) = tokio::join!(db.admit_wakeup(&second), db.admit_wakeup(&second));
    assert_ne!(left?, right?);
    db.defer_wakeup(&second, now).await?;
    assert_eq!(db.next_wakeup_ms().await?, None);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn archive_cancels_only_its_own_wakeups() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let db = StateRuntime::init(
        SqliteConfig::new_for_testing(home.as_path().abs()),
        "test".into(),
    )
    .await?;
    let _changes = db.subscribe_wakeups();
    let target = ThreadId::new();
    let sibling = ThreadId::new();
    for id in [target, sibling] {
        db.upsert_thread(&test_thread_metadata(&home, id, home.clone()))
            .await?;
        db.schedule_wakeup(id, 10, None, "").await?;
    }
    db.schedule_wakeup(sibling, 2200, None, "").await?;
    assert_eq!(db.next_wakeups().await?[&sibling.to_string()], 1);
    let future = chrono::Utc::now().timestamp_millis() + 30_000;
    db.schedule_wakeup(target, future, None, "").await?;
    assert_eq!(db.wakeup_thread_to_prepare(future).await?, Some(target));
    let mut metadata = db.get_thread(target).await?.unwrap();
    metadata.archived_at = Some(chrono::Utc::now());
    db.upsert_thread(&metadata).await?;
    assert_eq!(db.wakeup_thread_to_prepare(future).await?, None);
    assert_eq!(
        db.next_wakeups().await?,
        std::collections::HashMap::from([(sibling.to_string(), 1)])
    );
    assert!(db.schedule_wakeup(target, 20, None, "").await.is_err());
    assert_eq!(db.claim_wakeup(10).await?.unwrap().thread_id, sibling);
    assert!(db.claim_wakeup(10).await?.is_none());
    db.close().await;
    Ok(())
}
