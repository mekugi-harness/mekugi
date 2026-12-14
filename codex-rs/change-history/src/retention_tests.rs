use std::time::Duration;
use std::time::SystemTime;

use pretty_assertions::assert_eq;

use super::*;
use crate::ChangeHistoryStore;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[test]
fn prunes_only_stores_older_than_the_limit() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = root.path().join("session");
    ChangeHistoryStore::open(&store).map_err(io::Error::other)?;
    std::fs::write(root.path().join("note"), "kept")?;
    let now = SystemTime::now();

    let fresh = prune_stale_stores(root.path(), STALE_STORE_AGE, now + 29 * DAY)?;
    assert_eq!(fresh.removed, Vec::<PathBuf>::new());
    assert!(fresh.failed.is_empty());
    assert!(store.is_dir());

    let stale = prune_stale_stores(root.path(), STALE_STORE_AGE, now + 31 * DAY)?;
    assert_eq!(stale.removed, vec![store.clone()]);
    assert!(stale.failed.is_empty());
    assert!(!store.exists());
    assert_eq!(std::fs::read_to_string(root.path().join("note"))?, "kept");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_recent_index_write_keeps_an_old_store() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let store = root.path().join("session");
    std::fs::create_dir(&store)?;
    let old = SystemTime::now() - 40 * DAY;
    std::fs::File::open(&store)?.set_modified(old)?;
    std::fs::write(store.join("index.json"), "{}")?;
    std::fs::File::open(&store)?.set_modified(old)?;

    let prune = prune_stale_stores(root.path(), STALE_STORE_AGE, SystemTime::now())?;
    assert_eq!(prune.removed, Vec::<PathBuf>::new());
    assert!(store.join("index.json").exists());
    Ok(())
}

#[test]
fn a_missing_root_prunes_nothing() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let prune = prune_stale_stores(
        &root.path().join("absent"),
        STALE_STORE_AGE,
        SystemTime::now(),
    )?;
    assert_eq!(prune.removed, Vec::<PathBuf>::new());
    assert!(prune.failed.is_empty());
    Ok(())
}
