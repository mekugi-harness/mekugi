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

fn task_files(bytes: &[u8]) -> Sample {
    let path = PathBuf::from("/profile/agent-work/codex-example-2.json");
    Sample {
        directory: path.parent().map(Path::to_path_buf),
        files: Files::from([(
            path,
            Image {
                bytes: bytes.into(),
                mode: 0o600,
            },
        )]),
    }
}

// The executor sees ordinary filesystem endpoints. Only the retained card
// receives TaskLedger scope and the strict rewind drift check.
fn staged_task_write(
    store: &ChangeHistoryStore,
    path: &Path,
    before: Option<&Image>,
    after: &Image,
) -> anyhow::Result<FileEvidence> {
    let stage = |image: &Image| {
        store.stage_blob(
            image.bytes.as_ref(),
            EntryKind::Regular { mode: image.mode },
        )
    };
    let before = before.map_or(Ok(FileState::Missing), stage)?;
    let after = stage(after)?;
    Ok(FileEvidence {
        ui_spec: None,
        abs_path: path.to_owned(),
        rel_path: path.display().to_string(),
        kind: FileChangeKind::from_endpoints(&before, &after),
        before,
        after,
        coverage: CoverageStatus::Complete,
        moved_from: None,
        scope: codex_change_history::classify_change_scope(path, store.root(), None),
    })
}

fn settle(
    history: &mut History,
    operation: Operation,
    files: Sample,
) -> anyhow::Result<ChangeRecord> {
    let observation = history.observe(operation, files).unwrap();
    let pending = history.reserve(observation, Weak::new());
    pending.release();
    history.drain().pop().unwrap().1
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
    let removed = settle(&mut reopened, op("remove"), Sample::default())?;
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
    let current = task_files(b"{");
    let (path, observed) = current.files.first_key_value().unwrap();
    let store = ChangeHistoryStore::open(dir.path())?;
    let change = staged_task_write(&store, path, None, observed)?;
    assert!(
        history
            .rollback(&pending, Some(&store), &[change])
            .is_empty()
    );
    pending.release();
    assert!(history.drain().is_empty());
    assert!(
        history
            .observe(operation(dir.path(), "external", "t2"), Sample::default())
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
    second.release();
    assert!(history.drain().is_empty());
    let store = ChangeHistoryStore::open_existing(dir.path())?;
    assert_eq!(store.list_entries()?.len(), 1);
    first.release();
    let records = history
        .drain()
        .into_iter()
        .map(|(_, result)| result)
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
    next.release();
    assert!(history.drain().is_empty());
    drop(abandoned);
    let mut deliveries = history.drain().into_iter();
    assert!(deliveries.next().unwrap().1.is_err());
    let successor = deliveries.next().unwrap().1?;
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
    second_disk.files.insert(other_path.clone(), other.clone());
    let second = history.observe(op("shell"), second_disk).unwrap();
    let second = history.reserve(second, Weak::new());
    second.release();
    assert!(history.drain().is_empty());
    let store = ChangeHistoryStore::open_existing(dir.path())?;
    let earlier = task_files(b"B");
    let (path, observed) = earlier.files.first_key_value().unwrap();
    let change = staged_task_write(&store, path, expected.files.get(path), observed)?;
    assert!(
        history
            .rollback(&staged, Some(&store), &[change])
            .is_empty()
    );
    staged.release();
    let deliveries = history.drain();
    assert_eq!(deliveries.len(), 1);
    let successor = deliveries.into_iter().next().unwrap().1?;
    assert_eq!(successor.files.len(), 1);
    assert_eq!(successor.files[0].abs_path, other_path);
    assert!(successor.incomplete.is_none());
    expected.files.insert(other_path, other);
    assert!(history.observe(op("recheck"), expected).is_none());
    Ok(())
}

#[test]
fn task_ledger_shell_patch_excludes_real_same_file_rollback() -> anyhow::Result<()> {
    #[derive(Clone, Copy)]
    enum ShellSample {
        AfterTitle,
        BeforeTitleSnapshot,
        AtWorkspaceSignal,
    }

    for sample in [
        ShellSample::AfterTitle,
        ShellSample::BeforeTitleSnapshot,
        ShellSample::AtWorkspaceSignal,
    ] {
        let temp = tempfile::tempdir()?;
        let tasks = temp.path().canonicalize()?.join("agent-work");
        fs::create_dir(&tasks)?;
        let op = |id| {
            let mut op = operation(&temp.path().join("history"), id, "turn");
            op.task_directory = Some(tasks.clone());
            op
        };
        let mut history = History::default();
        let path = tasks.join("codex-example-2.json");
        let baseline = serde_json::json!({
            "title":"Original title","status":"active","cwd":tasks,"note":"Keep the checklist",
            "lines":[{"id":"item","outcome":"Verify it","source":"request","status":"pending"}]
        });
        let mut provisional = baseline.clone();
        provisional["title"] = "Discarded cell title".into();
        let mut expected = baseline.clone();
        expected["lines"][0]["status"] = "done".into();
        expected["lines"][0]["evidence"] = "Verified".into();
        let mut overlapping = expected.clone();
        overlapping["title"] = "Discarded cell title".into();

        fs::write(&path, serde_json::to_vec_pretty(&baseline)?)?;
        let open = op("open");
        let initial = snapshot(&open)?;
        history.establish_baseline(&open, &initial)?;
        let store = ChangeHistoryStore::open_existing(&open.store_dir)?;

        let fs_watch = history.begin(op("fs:rename-title"));
        let mut cell = history.reserve_fs(Weak::new(), "turn".into());
        let shell = history.begin(op("command-completes-item"));
        fs::write(&path, serde_json::to_vec_pretty(&provisional)?)?;
        let written = snapshot(&fs_watch.operation)?;
        let undo = staged_task_write(
            &store,
            &path,
            initial.files.get(&path),
            written.files.get(&path).unwrap(),
        )?;
        let mut fs_watch = Some(fs_watch);
        if !matches!(sample, ShellSample::BeforeTitleSnapshot) {
            let Watch {
                operation,
                lifetime,
                ..
            } = fs_watch.take().unwrap();
            let observed = history.observe(operation, written).unwrap();
            cell.slots
                .append(&mut history.reserve(observed, Weak::new()).slots);
            drop(lifetime);
        }

        if matches!(sample, ShellSample::AtWorkspaceSignal) {
            // Another FS call writes a workspace signal, giving the shell a
            // chance to finish before the signal call takes its task snapshot.
            let signal = history.begin(op("fs:workspace-signal"));
            let mut staged_signal = history.reserve_fs(Weak::new(), "turn".into());
            let signal_path = temp.path().canonicalize()?.join("signal");
            fs::write(&signal_path, b"go")?;
            fs::write(&path, serde_json::to_vec_pretty(&overlapping)?)?;
            let observed = history.observe(signal.operation, snapshot(&open)?).unwrap();
            staged_signal
                .slots
                .append(&mut history.reserve(observed, Weak::new()).slots);
            drop(signal.lifetime);
            assert!(history.observe(shell.operation, snapshot(&open)?).is_none());
            drop(shell.lifetime);

            let signal_image = Image {
                bytes: Arc::from(&b"go"[..]),
                mode: 0o600,
            };
            let signal_mode = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::metadata(&signal_path)?.permissions().mode() & 0o7777
                }
                #[cfg(not(unix))]
                {
                    0o666
                }
            };
            let mut undo_signal = staged_task_write(
                &store,
                &signal_path,
                None,
                &Image {
                    mode: signal_mode,
                    ..signal_image
                },
            )?;
            undo_signal.scope = ChangeScope::Workspace;
            store.rollback_captured(&codex_change_history::CapturedEvidence {
                files: vec![undo_signal],
                ..Default::default()
            })?;
            assert!(!signal_path.exists());
            // None of the signal's own raw edits is in the task directory.
            staged_signal.release();
        } else {
            fs::write(&path, serde_json::to_vec_pretty(&overlapping)?)?;
            let command = history.observe(shell.operation, snapshot(&open)?).unwrap();
            let command = history.reserve(command, Weak::new());
            command.release();
            drop(shell.lifetime);
        }
        assert!(history.drain().is_empty());
        assert_eq!(store.list_entries()?.len(), 1);
        if let Some(Watch { operation, .. }) = fs_watch {
            assert!(history.observe(operation, snapshot(&open)?).is_none());
        }

        // Exercise the actual executor rollback path: it must preserve the
        // shell's non-overlapping text while removing only the cell's title.
        store.rollback_captured(&codex_change_history::CapturedEvidence {
            files: vec![undo.clone()],
            ..Default::default()
        })?;
        let exact = fs::read(&path)?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&exact)?,
            expected
        );
        assert!(history.rollback(&cell, Some(&store), &[undo]).is_empty());
        cell.release();
        let deliveries = history.drain();
        assert_eq!(deliveries.len(), 1);
        let retained = deliveries.into_iter().next().unwrap().1?;
        assert!(retained.metadata.call_id.starts_with("task-ledger:group:"));
        assert_eq!(retained.files[0].scope, ChangeScope::TaskLedger);
        assert!(retained.incomplete.is_none());
        assert_eq!(
            store.read_file_state(&retained.id, &retained.files[0].after)?,
            FileSnapshot::Present(exact)
        );
        let files =
            codex_change_history::compose_diff(&store, std::slice::from_ref(&retained), &[])?;
        let patch = &files[0].unified_diff;
        assert!(
            patch
                .lines()
                .any(|line| line.starts_with('+') && line.contains("\"done\""))
        );
        assert!(!patch.contains("Discarded cell title"));
        let spec = retained.files[0].ui_spec.as_ref().unwrap();
        assert_eq!(spec["elements"]["task"]["props"]["title"], "Original title");
        assert_eq!(spec["elements"]["1"]["props"]["status"], "done");

        let mut restored = History::default();
        restored.establish_baseline(&open, &snapshot(&open)?)?;
        assert!(restored.observe(op("reopen"), snapshot(&open)?).is_none());
        fs::write(&path, b"{")?;
        let partial = settle(&mut restored, op("partial"), snapshot(&open)?)?;
        let spec = partial.files[0].ui_spec.as_ref().unwrap();
        assert_eq!(
            spec["elements"]["task"]["props"]["title"],
            "Previous · Original title"
        );
        assert_eq!(spec["elements"]["1"]["props"]["status"], "done");
    }
    Ok(())
}

#[test]
fn task_ledger_removal_rollback_preserves_updates_while_approval_waits() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let tasks = temp.path().canonicalize()?.join("agent-work");
    fs::create_dir(&tasks)?;
    let op = |id| {
        let mut op = operation(&temp.path().join("history"), id, "turn");
        op.task_directory = Some(tasks.clone());
        op
    };
    let path = tasks.join("codex-example-2.json");
    let mut value = serde_json::json!({
        "title":"Shipment","status":"active","cwd":tasks,"note":"Pending","lines":[]
    });
    fs::write(&path, serde_json::to_vec_pretty(&value)?)?;
    let mut history = History::default();
    let initial = op("open");
    history.establish_baseline(&initial, &snapshot(&initial)?)?;
    let store = ChangeHistoryStore::open_existing(&initial.store_dir)?;

    let mut removal = op("fs:remove-after-approval");
    removal.metadata.source_kind = ChangeSourceKind::AgentFs;
    let removal = history.begin(removal);
    let mut pending = history.reserve_fs(Weak::new(), "turn".into());
    let notes = ["Checking shipment", "Tracking confirmed", "Delivered"];
    for (index, note) in notes.into_iter().enumerate() {
        if index == 2 {
            let before_grant = op("approval-granted");
            let files = snapshot(&before_grant)?;
            history.after_review(&mut pending, Some((before_grant, files)));
        }
        // Two distinct states during the approval wait, and one after
        // grant dispatch but before the helper actually removes the file.
        let shell = history.begin(op(note));
        value["note"] = note.into();
        fs::write(&path, serde_json::to_vec_pretty(&value)?)?;
        let observed = history
            .observe(shell.operation, snapshot(&initial)?)
            .unwrap();
        history.reserve(observed, Weak::new()).release();
        drop(shell.lifetime);
        assert!(
            history.drain().is_empty(),
            "the admission barrier still holds chronology"
        );
    }

    let before = snapshot(&initial)?;
    let image = &before.files[&path];
    let deletion = FileEvidence {
        ui_spec: None,
        abs_path: path.clone(),
        rel_path: path.display().to_string(),
        kind: FileChangeKind::Delete,
        before: store.stage_blob(
            image.bytes.as_ref(),
            EntryKind::Regular { mode: image.mode },
        )?,
        after: FileState::Missing,
        coverage: CoverageStatus::Complete,
        scope: codex_change_history::classify_change_scope(&path, store.root(), None),
        moved_from: None,
    };
    fs::remove_file(&path)?;
    let observed = history
        .observe(removal.operation, snapshot(&initial)?)
        .unwrap();
    pending
        .slots
        .append(&mut history.reserve(observed, Weak::new()).slots);
    drop(removal.lifetime);
    store.rollback_captured(&codex_change_history::CapturedEvidence {
        files: vec![deletion.clone()],
        ..Default::default()
    })?;
    assert_eq!(fs::read(&path)?, image.bytes.as_ref());
    assert!(
        history
            .rollback(&pending, Some(&store), &[deletion])
            .is_empty()
    );
    pending.release();
    let records = history
        .drain()
        .into_iter()
        .map(|(_, result)| result)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(records.len(), notes.len());
    for (record, note) in records.iter().zip(notes) {
        assert!(record.incomplete.is_none());
        assert_eq!(record.files.len(), 1);
        assert_eq!(
            record.files[0].ui_spec.as_ref().unwrap()["elements"]["task"]["props"]["subtitle"],
            note
        );
        let FileSnapshot::Present(bytes) =
            store.read_file_state(&record.id, &record.files[0].after)?
        else {
            anyhow::bail!("the rolled-back removal must not publish a deletion");
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes)?["note"],
            note
        );
    }
    assert!(
        records
            .windows(2)
            .all(|pair| pair[0].files[0].after == pair[1].files[0].before)
    );
    let mut reopened = History::default();
    reopened.establish_baseline(&initial, &snapshot(&initial)?)?;
    assert!(
        reopened
            .observe(op("reopen"), snapshot(&initial)?)
            .is_none()
    );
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
    assert!(snapshot(&op)?.files.is_empty());
    std::os::unix::fs::symlink(&target, &directory)?;
    let file = target.join("codex-example.json");
    fs::write(&file, b"one")?;
    assert!(op.is_task_file(&file));
    assert!(snapshot(&op)?.files.contains_key(&file));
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

#[cfg(unix)]
#[test]
fn task_ledger_rolled_back_directory_link_is_not_a_task_deletion() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let target = root.join("durable");
    let alias = root.join("agent-work");
    fs::create_dir(&target)?;
    std::os::unix::fs::symlink(&target, &alias)?;
    let first = target.join("codex-example.json");
    let second = target.join("codex-example-2.json");
    fs::write(&first, b"unchanged")?;
    fs::write(&second, b"initial")?;
    let op = |id| {
        let mut op = operation(&root.join("store"), id, "turn");
        op.task_directory = Some(alias.clone());
        op
    };
    let mut history = History::default();
    let open = op("open");
    history.establish_baseline(&open, &snapshot(&open)?)?;
    let store = ChangeHistoryStore::open_existing(&open.store_dir)?;
    for concurrent_edit in [false, true] {
        let link = FileEvidence {
            ui_spec: None,
            abs_path: alias.clone(),
            rel_path: alias.display().to_string(),
            kind: FileChangeKind::Delete,
            before: store.stage_blob(target.as_os_str().as_encoded_bytes(), EntryKind::Symlink)?,
            after: FileState::Missing,
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::External,
            moved_from: None,
        };
        let mut pending = history.reserve_fs(Weak::new(), "turn".into());
        fs::remove_file(&alias)?;
        let hidden = history.observe(op("unlink"), snapshot(&open)?).unwrap();
        pending
            .slots
            .append(&mut history.reserve(hidden, Weak::new()).slots);
        if concurrent_edit {
            fs::write(&second, b"updated")?;
        }
        let undo = codex_change_history::CapturedEvidence {
            files: vec![link],
            ..Default::default()
        };
        store.rollback_captured(&undo)?;
        history.restore_alias(&pending, &alias, &undo.files)?;
        pending.release();
        assert!(history.drain().is_empty());
        assert_eq!(store.list_entries()?.len(), 1);
        if concurrent_edit {
            let mut external = op("outside");
            external.metadata.summary = Some("ledger external".into());
            let record = settle(&mut history, external, snapshot(&open)?)?;
            assert_eq!(record.files.len(), 1);
            assert_eq!(record.files[0].abs_path, second);
            assert_eq!(record.files[0].kind, FileChangeKind::Modify);
        }
        assert!(history.observe(op("next"), snapshot(&open)?).is_none());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn task_ledger_link_replacement_keeps_a_real_deletion_and_recreation() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let target = root.join("durable");
    let alias = root.join("agent-work");
    fs::create_dir(&target)?;
    std::os::unix::fs::symlink(&target, &alias)?;
    let path = target.join("codex-example.json");
    fs::write(&path, b"same")?;
    let op = |id| {
        let mut op = operation(&root.join("store"), id, "turn");
        op.task_directory = Some(alias.clone());
        op
    };
    let mut history = History::default();
    let open = op("open");
    history.establish_baseline(&open, &snapshot(&open)?)?;
    let store = ChangeHistoryStore::open_existing(&open.store_dir)?;
    let link = FileEvidence {
        ui_spec: None,
        abs_path: alias.clone(),
        rel_path: alias.display().to_string(),
        kind: FileChangeKind::Modify,
        before: store.stage_blob(target.as_os_str().as_encoded_bytes(), EntryKind::Symlink)?,
        after: store.stage_blob(b"durable".as_slice(), EntryKind::Symlink)?,
        coverage: CoverageStatus::Complete,
        scope: ChangeScope::External,
        moved_from: None,
    };
    let pending = history.reserve_fs(Weak::new(), "turn".into());
    let replacement = root.join("replacement");
    std::os::unix::fs::symlink("durable", &replacement)?;
    fs::rename(&replacement, &alias)?;
    assert!(history.observe(op("replace"), snapshot(&open)?).is_none());
    fs::remove_file(&path)?;
    let deletion = history.observe(op("delete"), snapshot(&open)?).unwrap();
    history.reserve(deletion, Weak::new()).release();
    fs::write(&path, b"same")?;
    let creation = history.observe(op("recreate"), snapshot(&open)?).unwrap();
    history.reserve(creation, Weak::new()).release();
    let undo = codex_change_history::CapturedEvidence {
        files: vec![link],
        ..Default::default()
    };
    store.rollback_captured(&undo)?;
    history.restore_alias(&pending, &alias, &undo.files)?;
    pending.release();
    let changes = history
        .drain()
        .into_iter()
        .map(|(_, result)| result)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].files[0].kind, FileChangeKind::Delete);
    assert_eq!(changes[1].files[0].kind, FileChangeKind::Add);
    assert_eq!(changes[0].files[0].before, changes[1].files[0].after);
    assert!(history.observe(op("next"), snapshot(&open)?).is_none());
    Ok(())
}
