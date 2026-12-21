use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use codex_file_system::AgentFsOp;
use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use codex_file_system::AgentFsWriteFlag;
use codex_file_system::FILE_WRITE_CHUNK_SIZE;
use codex_file_system::FileSystemSandboxContext;
use codex_protocol::SessionId;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use test_case::test_case;

use crate::support::FileSystemImplementation;
use crate::support::absolute_path;
use crate::support::create_file_system_context;

#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authored_content_survives_transport_and_exclusive_create(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let context = create_file_system_context(implementation).await?;
    let tmp = tempfile::tempdir()?;
    let session_id = SessionId::new();
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::Disabled,
        PathUri::from_host_native_path(tmp.path())?,
    );
    let request = |op| AgentFsRequest {
        op,
        sandbox: sandbox.clone(),
        capture_store: None,
        session_id,
    };
    let mut data = "\0".repeat(3 * FILE_WRITE_CHUNK_SIZE - 1);
    // Multibyte replacement would corrupt the text if chunks were individually decoded.
    data.push('界');
    let write = |flag| {
        request(AgentFsOp::WriteFile {
            path: "data".into(),
            data: data.clone(),
            flag,
            mode: None,
            encoding: None,
        })
    };
    match context
        .file_system
        .agent_fs(write(AgentFsWriteFlag::Wx))
        .await?
    {
        AgentFsResult::Done { value: None } => {}
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("unexpected write result"),
    }
    assert!(
        matches!(context.file_system.agent_fs(write(AgentFsWriteFlag::Wx)).await?,
        AgentFsResult::Error(error) if error.code == "EEXIST")
    );
    assert_eq!(std::fs::read(tmp.path().join("data"))?, data.as_bytes());
    match context
        .file_system
        .agent_fs(request(AgentFsOp::ReadFile {
            path: "data".into(),
            encoding: None,
        }))
        .await?
    {
        AgentFsResult::Done { value: Some(text) } => assert!(text == data),
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("unexpected read result"),
    }
    std::fs::write(tmp.path().join("malformed"), b"ok\xff\xef\xbf\xbd")?;
    match context
        .file_system
        .agent_fs(request(AgentFsOp::ReadFile {
            path: "malformed".into(),
            encoding: None,
        }))
        .await?
    {
        AgentFsResult::MalformedText { lossy } => assert_eq!(lossy, "ok\u{FFFD}\u{FFFD}"),
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("unexpected malformed read result"),
    }
    #[cfg(target_os = "linux")]
    {
        let result = context
            .file_system
            .agent_fs(request(AgentFsOp::WriteFile {
                path: "/dev/full".into(),
                data,
                flag: AgentFsWriteFlag::W,
                mode: None,
                encoding: None,
            }))
            .await?;
        assert!(matches!(result, AgentFsResult::Error(error) if error.code == "ENOSPC"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_read_helper_removes_local_tree_without_reading_executor_home() -> Result<()> {
    let context = create_file_system_context(FileSystemImplementation::Local).await?;
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path().join("workspace");
    let tree = cwd.join("local");
    std::fs::create_dir_all(&tree)?;
    std::fs::write(tree.join("file"), "authored")?;
    std::fs::write(tmp.path().join("outside"), "private")?;
    let sandbox = crate::support::workspace_write_sandbox(cwd);
    let session_id = SessionId::new();
    let request = |op| AgentFsRequest {
        op,
        sandbox: sandbox.clone(),
        capture_store: None,
        session_id,
    };
    let result = context
        .file_system
        .agent_fs(request(AgentFsOp::Rm {
            path: "local".into(),
            recursive: true,
            force: false,
        }))
        .await?;
    match result {
        AgentFsResult::Done { value: None } => {}
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("expected locally admitted removal"),
    }
    assert!(!tree.exists());
    let read = context
        .file_system
        .agent_fs(request(AgentFsOp::ReadFile {
            path: "../outside".into(),
            encoding: None,
        }))
        .await?;
    assert!(matches!(
        read,
        AgentFsResult::Done { value: Some(text) } if text == "private"
    ));
    assert_eq!(std::fs::read(tmp.path().join("outside"))?, b"private");
    Ok(())
}

#[test_case(FileSystemImplementation::Local; "local_helper")]
#[test_case(FileSystemImplementation::Remote; "remote_helper")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_tree_review_is_one_shot_and_bound_to_the_original_tree(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let context = create_file_system_context(implementation).await?;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let cwd = root.join("cwd");
    let external = root.join("external");
    std::fs::create_dir(&cwd)?;
    std::fs::create_dir(&external)?;
    let sentinel = external.join("sentinel");
    std::fs::write(&sentinel, "reviewed")?;

    let policy = |writable| {
        FileSystemSandboxPolicy::restricted(vec![
            FileSystemSandboxEntry::new(
                FileSystemPath::Special {
                    value: FileSystemSpecialPath::Root,
                },
                FileSystemAccessMode::Read,
            ),
            FileSystemSandboxEntry::new(
                FileSystemPath::Path {
                    path: absolute_path(writable).into(),
                },
                FileSystemAccessMode::Write,
            ),
        ])
    };
    let session_id = SessionId::new();
    let request = |writable| -> Result<AgentFsRequest> {
        Ok(AgentFsRequest {
            op: AgentFsOp::Rm {
                path: "../external".into(),
                recursive: true,
                force: false,
            },
            sandbox: FileSystemSandboxContext::from_permission_profile(
                PermissionProfile::from_runtime_permissions(
                    &policy(writable),
                    NetworkSandboxPolicy::Restricted,
                ),
                PathUri::from_host_native_path(&cwd)?,
            ),
            capture_store: None,
            session_id,
        })
    };
    let review = |result| match result {
        AgentFsResult::Review { path, pending } => {
            assert_eq!(std::path::Path::new(&path), external.as_path());
            Ok(pending)
        }
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("external tree was not reviewed"),
    };
    drop(review(
        context.file_system.agent_fs(request(root.clone())?).await?,
    )?);
    assert_eq!(std::fs::read(&sentinel)?, b"reviewed");
    let pending = review(context.file_system.agent_fs(request(root.clone())?).await?)?;
    let original = root.join("original");
    std::fs::rename(&external, &original)?;
    std::fs::create_dir(&external)?;
    std::fs::write(&sentinel, "replacement")?;
    assert!(matches!(pending.await?, AgentFsResult::Error(_)));
    assert_eq!(std::fs::read(&sentinel)?, b"replacement");
    assert_eq!(std::fs::read(original.join("sentinel"))?, b"reviewed");

    // The selected profile restricts evidence. Host permissions and review
    // govern the actual operation, including outside the writable root.
    let granted = review(context.file_system.agent_fs(request(cwd.clone())?).await?)?;
    assert!(matches!(
        granted.await?,
        AgentFsResult::Done { value: None }
    ));
    assert!(!external.exists());
    Ok(())
}

#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_fifo_read_closes_its_blocked_reader(
    implementation: FileSystemImplementation,
) -> Result<()> {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    use std::time::Duration;

    let context = create_file_system_context(implementation).await?;
    let tmp = tempfile::tempdir()?;
    let fifo = tmp.path().join("pipe");
    let output = std::process::Command::new("mkfifo").arg(&fifo).output()?;
    anyhow::ensure!(
        output.status.success(),
        "mkfifo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = AgentFsRequest {
        op: AgentFsOp::ReadFile {
            path: "pipe".into(),
            encoding: None,
        },
        sandbox: FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::Disabled,
            PathUri::from_host_native_path(tmp.path())?,
        ),
        capture_store: None,
        session_id: SessionId::new(),
    };
    let fs = std::sync::Arc::clone(&context.file_system);
    let reader = tokio::spawn(async move { fs.agent_fs(request).await });
    // ENXIO until the executor has opened the other end. Holding this
    // writer without sending bytes then leaves the consumer blocked.
    let open_writer = || {
        openat(
            CWD,
            &fifo,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
    };
    let writer = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match open_writer() {
                Err(rustix::io::Errno::NXIO) => tokio::time::sleep(Duration::from_millis(10)).await,
                result => break result,
            }
        }
    })
    .await??;
    reader.abort();
    assert!(matches!(reader.await, Err(err) if err.is_cancelled()));
    // Keep the first writer open so EOF cannot unblock the reader. A new
    // nonblocking writer gets ENXIO only once the last reader is gone.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match open_writer() {
                Err(rustix::io::Errno::NXIO) => return Ok(()),
                Err(err) => return Err(err),
                Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .context("cancelled operation retained the FIFO reader")??;
    drop(writer);
    Ok(())
}

#[cfg(unix)]
#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_observes_the_followed_binary_and_keeps_the_write_result(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let context = create_file_system_context(implementation).await?;
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    std::fs::write(root.join("target"), b"\xff\0before")?;
    std::os::unix::fs::symlink("target", root.join("alias"))?;
    std::fs::write(root.join(".ignore"), "private\n")?;
    std::fs::write(root.join(".gitignore"), "/.worktrees/\n")?;
    std::fs::create_dir_all(root.join(".worktrees/nested"))?;
    let session_id = SessionId::new();
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::Disabled,
        PathUri::from_host_native_path(&root)?,
    );
    let data = "x".repeat(FILE_WRITE_CHUNK_SIZE + 1);
    let store_root = tempfile::tempdir()?;
    let store_dir = store_root.path().join("store");
    let request = |path: &str, contents: &str| AgentFsRequest {
        op: AgentFsOp::WriteFile {
            path: path.into(),
            data: contents.into(),
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: None,
        },
        capture_store: Some(store_dir.clone()),
        session_id,
        sandbox: sandbox.clone(),
    };
    let result = context
        .file_system
        .agent_fs(request("alias", &data))
        .await?;
    let AgentFsResult::Captured { evidence, result } = result else {
        bail!("missing fs evidence")
    };
    assert!(matches!(*result, AgentFsResult::Done { value: None }));
    assert_eq!(evidence.incomplete, None);
    assert_eq!(evidence.files.len(), 1);
    let file = &evidence.files[0];
    assert_eq!(&file.abs_path, &root.join("target"));
    let store = codex_change_history::ChangeHistoryStore::open_existing(&store_dir)?;
    let id = codex_change_history::ChangeId::new("amber", 1)?;
    assert_eq!(
        store.read_file_state(&id, &file.before)?,
        codex_change_history::FileSnapshot::Present(b"\xff\0before".to_vec())
    );
    assert_eq!(
        store.read_file_state(&id, &file.after)?,
        codex_change_history::FileSnapshot::Present(data.clone().into_bytes())
    );
    let AgentFsResult::Captured {
        evidence: noop_evidence,
        result: noop_result,
    } = context
        .file_system
        .agent_fs(request("alias", &data))
        .await?
    else {
        bail!("expected unchanged observation on no-op writeFile")
    };
    assert!(matches!(*noop_result, AgentFsResult::Done { value: None }));
    assert!(noop_evidence.files.is_empty());
    assert_eq!(noop_evidence.incomplete, None);
    assert_eq!(noop_evidence.unchanged, vec!["target".to_string()]);
    std::fs::write(root.join("private"), "ignored before")?;
    let ignored = context
        .file_system
        .agent_fs(request("private", "ignored after"))
        .await?;
    let AgentFsResult::Captured {
        evidence: ignored_evidence,
        result: ignored_result,
    } = ignored
    else {
        bail!("missing fs evidence for .ignore-matched file")
    };
    assert!(matches!(
        *ignored_result,
        AgentFsResult::Done { value: None }
    ));
    assert_eq!(ignored_evidence.incomplete, None);
    assert_eq!(ignored_evidence.files.len(), 1);
    assert_eq!(ignored_evidence.files[0].rel_path, "private");
    assert_eq!(
        store.read_file_state(&id, &ignored_evidence.files[0].before)?,
        codex_change_history::FileSnapshot::Present(b"ignored before".to_vec())
    );
    assert_eq!(
        store.read_file_state(&id, &ignored_evidence.files[0].after)?,
        codex_change_history::FileSnapshot::Present(b"ignored after".to_vec())
    );
    assert_eq!(
        std::fs::read_to_string(root.join("private"))?,
        "ignored after"
    );

    let nested = context
        .file_system
        .agent_fs(request(".worktrees/nested/edit.txt", "nested after"))
        .await?;
    let AgentFsResult::Captured {
        evidence: nested_evidence,
        result: nested_result,
    } = nested
    else {
        bail!("missing fs evidence for .gitignore-matched nested worktree file")
    };
    assert!(matches!(
        *nested_result,
        AgentFsResult::Done { value: None }
    ));
    assert_eq!(nested_evidence.incomplete, None);
    assert_eq!(nested_evidence.files.len(), 1);
    assert_eq!(
        nested_evidence.files[0].rel_path,
        ".worktrees/nested/edit.txt"
    );
    assert_eq!(
        store.read_file_state(&id, &nested_evidence.files[0].after)?,
        codex_change_history::FileSnapshot::Present(b"nested after".to_vec())
    );

    std::fs::hard_link(root.join("target"), root.join("second-name"))?;
    let linked = context
        .file_system
        .agent_fs(request("target", "shared bytes"))
        .await?;
    assert_eq!(std::fs::read(root.join("second-name"))?, b"shared bytes");
    let AgentFsResult::Captured { evidence, .. } = linked else {
        bail!("missing hard-link evidence")
    };
    assert!(evidence.incomplete.is_some());
    assert_eq!(evidence.files.len(), 1);
    Ok(())
}

#[cfg(unix)]
#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_temp_data_keeps_no_undo_copy(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let context = create_file_system_context(implementation).await?;
    let workspace = tempfile::tempdir()?;
    let root = workspace.path().canonicalize()?;
    std::fs::write(root.join("tracked"), "workspace")?;
    let scratch = tempfile::tempdir_in("/var/tmp")?;
    let tree = scratch.path().join("tree");
    std::fs::create_dir(&tree)?;
    std::fs::write(tree.join("blob"), "scratch")?;
    let store_root = tempfile::tempdir()?;
    let store_dir = store_root.path().join("store");
    let session_id = SessionId::new();
    let request = |path: &str| AgentFsRequest {
        op: AgentFsOp::Rm {
            path: path.into(),
            recursive: true,
            force: false,
        },
        sandbox: FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::Disabled,
            PathUri::from_host_native_path(&root).expect("workspace uri"),
        ),
        capture_store: Some(store_dir.clone()),
        session_id,
    };

    let removed = context
        .file_system
        .agent_fs(request(tree.to_str().context("utf-8 temp path")?))
        .await?;
    // External trees pause for review; approval polls the same helper.
    let removed = match removed {
        AgentFsResult::Review { pending, .. } => pending.await?,
        other => other,
    };
    match removed {
        AgentFsResult::Done { value: None } => {}
        AgentFsResult::Error(error) => bail!("{}", error.message),
        AgentFsResult::Captured { .. } => bail!("temp removal kept an undo capture"),
        _ => bail!("unexpected removal result"),
    }
    assert!(!tree.exists());
    let blobs = std::fs::read_dir(store_dir.join("blobs")).map_or(0, Iterator::count);
    assert_eq!(blobs, 0);

    let tracked = context.file_system.agent_fs(request("tracked")).await?;
    let AgentFsResult::Captured { evidence, .. } = tracked else {
        bail!("workspace removal lost its undo capture")
    };
    assert_eq!(evidence.files.len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_journal_only_restores_its_own_observed_mutations() -> Result<()> {
    let context = create_file_system_context(FileSystemImplementation::Remote).await?;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("file");
    std::fs::write(&path, b"before\0")?;
    let journal = context.file_system.remote_fs_journal().await?;
    let request = AgentFsRequest {
        op: AgentFsOp::WriteFile {
            path: "file".into(),
            data: "after".into(),
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: None,
        },
        sandbox: FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::Disabled,
            PathUri::from_host_native_path(tmp.path())?,
        ),
        capture_store: Some(tmp.path().join("store")),
        session_id: SessionId::new(),
    };
    assert!(matches!(
        journal.execute("first".into(), request.clone()).await?,
        AgentFsResult::Captured { .. }
    ));
    let other = context.file_system.remote_fs_journal().await?;
    assert!(other.rollback("first".into()).await.is_err());
    assert_eq!(std::fs::read(&path)?, b"after");
    journal.rollback("first".into()).await?;
    assert_eq!(std::fs::read(&path)?, b"before\0");
    assert!(journal.rollback("first".into()).await.is_err());
    journal.execute("second".into(), request).await?;
    std::fs::write(&path, "external")?;
    assert!(journal.rollback("second".into()).await.is_err());
    assert_eq!(std::fs::read(path)?, b"external");
    Ok(())
}

#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_fifo_write_can_be_cancelled_without_a_peer(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let context = create_file_system_context(implementation).await?;
    let tmp = tempfile::tempdir()?;
    let fifo = tmp.path().join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()?
            .success()
    );
    let request = AgentFsRequest {
        op: AgentFsOp::WriteFile {
            path: "pipe".into(),
            data: "waiting".into(),
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: None,
        },
        sandbox: FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::Disabled,
            PathUri::from_host_native_path(tmp.path())?,
        ),
        capture_store: Some(tmp.path().join("store")),
        session_id: SessionId::new(),
    };
    let AgentFsResult::Interruptible { pending } = context.file_system.agent_fs(request).await?
    else {
        bail!("write did not offer cancellation");
    };
    drop(pending);
    Ok(())
}
