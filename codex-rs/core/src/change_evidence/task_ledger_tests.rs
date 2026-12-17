use super::*;

fn operation(root: &Path, id: &str, turn: &str) -> Operation {
    Operation {
        task_directory: Some(PathBuf::from("/profile/agent-work")),
        store_dir: root.to_owned(),
        started_at_ms: 42,
        metadata: ChangeMetadata {
            thread_id: "example".into(),
            session_id: "example".into(),
            turn_id: turn.into(),
            call_id: format!("task-ledger:{id}"),
            author: None,
            source_kind: ChangeSourceKind::GitShell,
            workspace_root: root.to_owned(),
            created_at: 0,
            exit_code: None,
            summary: None,
        },
    }
}

fn task_files(bytes: &[u8]) -> Files {
    let path = PathBuf::from("/profile/agent-work/codex-example-2.json");
    Files::from([(
        path,
        Image {
            bytes: bytes.into(),
            mode: 0o600,
        },
    )])
}

#[test]
fn task_ledger_reopens_exact_images_and_last_valid_before_second_partial_write()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let op = |id| operation(dir.path(), id, "turn");
    let mut history = History::default();
    let valid = br#"{"title":"Ship","status":"active","cwd":"/repo","note":"Test","lines":[]}"#;
    let first = history
        .observe(op("one"), task_files(valid))
        .unwrap()
        .record()?;
    assert_eq!(first.files[0].before, FileState::Missing);
    assert_eq!(first.files[0].scope, ChangeScope::TaskLedger);
    assert!(history.observe(op("noop"), task_files(valid)).is_none());
    let broken = history
        .observe(op("two"), task_files(b"{"))
        .unwrap()
        .record()?;
    let mut reopened = History::default();
    reopened.restore(&op("resume"))?;
    assert!(reopened.observe(op("same"), task_files(b"{")).is_none());
    let next = reopened
        .observe(op("three"), task_files(b"{!"))
        .unwrap()
        .record()?;
    assert_eq!(broken.files[0].after, next.files[0].before);
    let spec = next.files[0].ui_spec.as_ref().unwrap();
    assert_eq!(spec["elements"]["warning"]["type"], "Callout");
    assert_eq!(
        spec["elements"]["task"]["props"]["title"],
        "Previous · Ship"
    );
    let removed = reopened
        .observe(op("remove"), Files::new())
        .unwrap()
        .record()?;
    assert_eq!(removed.files[0].after, FileState::Missing);
    let store = ChangeHistoryStore::open_existing(dir.path())?;
    assert_eq!(
        store.read_file_state(&removed.id, &removed.files[0].before)?,
        FileSnapshot::Present(b"{!".to_vec())
    );
    Ok(())
}

#[test]
fn task_ledger_overlapping_observations_share_authorship_and_abandoned_watches_expire()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut history = History::default();
    let first = history.begin(operation(dir.path(), "one", "t1"));
    let second = history.begin(operation(dir.path(), "two", "t2"));
    let pending = history
        .observe(second.operation, task_files(b"partial"))
        .unwrap();
    assert!(
        pending
            .operation
            .metadata
            .call_id
            .starts_with("task-ledger:group:")
    );
    let summary = pending.operation.metadata.summary.unwrap();
    assert!(summary.contains("task-ledger:one") && summary.contains("task-ledger:two"));
    assert!(pending.incomplete.is_some());
    drop(second.lifetime);
    drop(first);
    let third = history.begin(operation(dir.path(), "three", "t3"));
    let single = history
        .observe(third.operation, task_files(b"final"))
        .unwrap();
    assert_eq!(single.operation.metadata.call_id, "task-ledger:three");
    assert!(single.incomplete.is_none());
    Ok(())
}

#[test]
fn task_ledger_rollback_does_not_reappear_as_an_external_change() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let observer = Observer::default();
    let pending = observer
        .0
        .lock()
        .unwrap()
        .observe(operation(dir.path(), "fs", "t1"), task_files(b"{"))
        .unwrap();
    pending.rolled_back(&observer);
    assert!(
        observer
            .0
            .lock()
            .unwrap()
            .observe(operation(dir.path(), "external", "t2"), Files::new())
            .is_none()
    );
    assert!(!dir.path().join("index.json").exists());
    Ok(())
}

#[test]
fn task_ledger_first_success_after_unavailable_store_is_not_a_creation() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("history");
    let op = operation(&dir, "open", "turn");
    let mut history = History::default();
    let existing = task_files(b"{");
    std::fs::write(&dir, b"not a directory")?;
    assert!(history.establish_baseline(&op, &existing).is_err());
    assert!(!history.initialized);
    std::fs::remove_file(&dir)?;
    history.establish_baseline(&op, &existing)?;
    assert!(history.observe(op, existing).is_none());
    let store = ChangeHistoryStore::open_existing(&dir)?;
    let entries = store.list_entries()?;
    assert_eq!(entries.len(), 1);
    let baseline = store.get_record(&entries[0].id)?;
    assert!(baseline.metadata.turn_id.is_empty());
    assert_eq!(baseline.files[0].before, baseline.files[0].after);
    assert_eq!(
        store.read_file_state(&baseline.id, &baseline.files[0].before)?,
        FileSnapshot::Present(b"{".to_vec())
    );
    Ok(())
}
