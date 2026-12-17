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

fn settle(
    history: &mut History,
    operation: Operation,
    files: Files,
) -> anyhow::Result<ChangeRecord> {
    let observation = history.observe(operation, files).unwrap();
    let pending = history.reserve(observation, Weak::new());
    pending.finish(Disposition::Commit);
    Ok(history.drain().pop().unwrap().1?.unwrap())
}

#[test]
fn task_ledger_reopens_exact_images_and_last_valid_before_second_partial_write()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let op = |id| operation(dir.path(), id, "turn");
    let mut history = History::default();
    let valid = br#"{"title":"Ship","status":"active","cwd":"/repo","note":"Test","lines":[]}"#;
    let first = settle(&mut history, op("one"), task_files(valid))?;
    assert_eq!(first.files[0].before, FileState::Missing);
    assert_eq!(first.files[0].scope, ChangeScope::TaskLedger);
    assert!(history.observe(op("noop"), task_files(valid)).is_none());
    let broken = settle(&mut history, op("two"), task_files(b"{"))?;
    let mut reopened = History::default();
    reopened.restore(&op("resume"))?;
    assert!(reopened.observe(op("same"), task_files(b"{")).is_none());
    let next = settle(&mut reopened, op("three"), task_files(b"{!"))?;
    assert_eq!(broken.files[0].after, next.files[0].before);
    let spec = next.files[0].ui_spec.as_ref().unwrap();
    assert_eq!(spec["elements"]["warning"]["type"], "Callout");
    assert_eq!(
        spec["elements"]["task"]["props"]["title"],
        "Previous · Ship"
    );
    let removed = settle(&mut reopened, op("remove"), Files::new())?;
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

    let mut history = History::default();
    let observation = history
        .observe(operation(dir.path(), "fs", "t1"), task_files(b"{"))
        .unwrap();
    let pending = history.reserve(observation, Weak::new());
    history.rollback(&pending.changes);
    pending.finish(Disposition::RolledBack);
    assert!(history.drain().is_empty());
    assert!(
        history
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

#[test]
fn task_ledger_overlaps_publish_in_observation_order_after_reopen() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let op = |id| operation(dir.path(), id, "turn");
    let mut history = History::default();
    history.establish_baseline(&op("open"), &task_files(b"A"))?;
    let first_watch = history.begin(op("first"));
    let second_watch = history.begin(op("second"));
    let first = history
        .observe(first_watch.operation, task_files(b"B"))
        .unwrap();
    let first = history.reserve(first, Weak::new());
    drop(first_watch.lifetime);
    let second = history
        .observe(second_watch.operation, task_files(b"C"))
        .unwrap();
    let second = history.reserve(second, Weak::new());
    drop(second_watch.lifetime);

    // The second shell finishes publication first. It cannot block or
    // expose an edit before the first shell settles.
    second.finish(Disposition::Commit);
    assert!(history.drain().is_empty());
    let store = ChangeHistoryStore::open_existing(dir.path())?;
    assert_eq!(store.list_entries()?.len(), 1);
    first.finish(Disposition::Commit);
    let records = history
        .drain()
        .into_iter()
        .map(|(_, result)| result.map(Option::unwrap))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(records.len(), 2);
    assert!(records[0].sequence < records[1].sequence);
    assert_eq!(records[0].files[0].after, records[1].files[0].before);
    assert_eq!(
        store.read_file_state(&records[0].id, &records[0].files[0].before)?,
        FileSnapshot::Present(b"A".to_vec())
    );
    assert_eq!(
        store.read_file_state(&records[1].id, &records[1].files[0].after)?,
        FileSnapshot::Present(b"C".to_vec())
    );

    let mut reopened = History::default();
    reopened.establish_baseline(&op("resume"), &task_files(b"C"))?;
    assert!(reopened.observe(op("resume"), task_files(b"C")).is_none());
    Ok(())
}

#[test]
fn task_ledger_abandoned_observation_does_not_strand_ready_successor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let op = |id| operation(dir.path(), id, "turn");
    let mut history = History::default();
    history.establish_baseline(&op("open"), &task_files(b"A"))?;
    let abandoned = history.observe(op("abandoned"), task_files(b"B")).unwrap();
    let abandoned = history.reserve(abandoned, Weak::new());
    let next = history.observe(op("next"), task_files(b"C")).unwrap();
    let next = history.reserve(next, Weak::new());
    next.finish(Disposition::Commit);
    assert!(history.drain().is_empty());
    drop(abandoned);
    let mut deliveries = history.drain().into_iter();
    assert!(deliveries.next().unwrap().1.is_err());
    let successor = deliveries.next().unwrap().1?.unwrap();
    assert!(successor.incomplete.is_some());
    let store = ChangeHistoryStore::open_existing(dir.path())?;
    assert_eq!(store.list_entries()?.len(), 2);
    assert_eq!(
        store.read_file_state(&successor.id, &successor.files[0].before)?,
        FileSnapshot::Present(b"A".to_vec())
    );
    assert_eq!(
        store.read_file_state(&successor.id, &successor.files[0].after)?,
        FileSnapshot::Present(b"C".to_vec())
    );
    Ok(())
}

#[test]
fn task_ledger_rolled_back_predecessor_never_publishes_or_blocks_another_path() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let op = |id| operation(dir.path(), id, "turn");
    let mut history = History::default();
    let mut expected = task_files(b"A");
    history.establish_baseline(&op("open"), &expected)?;
    let staged = history.observe(op("cell"), task_files(b"B")).unwrap();
    let staged = history.reserve(staged, Weak::new());
    let other_path = PathBuf::from("/profile/agent-work/codex-example-3.json");
    let other = Image {
        bytes: b"C".as_slice().into(),
        mode: 0o600,
    };
    let mut second_disk = task_files(b"B");
    second_disk.insert(other_path.clone(), other.clone());
    let second = history.observe(op("shell"), second_disk).unwrap();
    let second = history.reserve(second, Weak::new());
    second.finish(Disposition::Commit);
    assert!(history.drain().is_empty());
    history.rollback(&staged.changes);
    staged.finish(Disposition::RolledBack);
    let deliveries = history.drain();
    assert_eq!(deliveries.len(), 1);
    let successor = deliveries.into_iter().next().unwrap().1?.unwrap();
    assert_eq!(successor.files.len(), 1);
    assert_eq!(successor.files[0].abs_path, other_path);
    assert!(successor.incomplete.is_none());
    expected.insert(other_path, other);
    assert!(history.observe(op("recheck"), expected).is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn task_ledger_aliases_resolve_only_the_directory() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let directory = root.join("agent-work");
    let target = root.join("durable");
    fs::create_dir(&target)?;
    let mut op = operation(&root, "aliased", "turn");
    op.task_directory = Some(directory.clone());
    assert!(snapshot(&op)?.is_empty());
    std::os::unix::fs::symlink(&target, &directory)?;
    let file = target.join("codex-example.json");
    fs::write(&file, b"one")?;
    assert!(op.is_task_file(&file));
    assert!(snapshot(&op)?.contains_key(&file));
    fs::remove_file(&file)?;
    assert!(op.is_task_file(&file));

    let outside = root.join("codex-example.json");
    fs::write(&outside, b"unrelated")?;
    std::os::unix::fs::symlink(&outside, &file)?;
    assert!(!op.is_task_file(&outside));
    assert!(snapshot(&op).is_err());

    fs::remove_file(&directory)?;
    fs::create_dir(&directory)?;
    assert!(!op.is_task_file(&file));
    Ok(())
}
