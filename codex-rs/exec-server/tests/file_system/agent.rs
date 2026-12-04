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
        }))
        .await?
    {
        AgentFsResult::Done { value: Some(text) } => assert!(text == data),
        AgentFsResult::Error(error) => bail!("{}", error.message),
        _ => bail!("unexpected read result"),
    }
    #[cfg(target_os = "linux")]
    {
        let result = context
            .file_system
            .agent_fs(request(AgentFsOp::WriteFile {
                path: "/dev/full".into(),
                data,
                flag: AgentFsWriteFlag::W,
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
        }))
        .await?;
    assert!(matches!(read, AgentFsResult::Error(_)));
    assert_eq!(std::fs::read(tmp.path().join("outside"))?, b"private");
    Ok(())
}

#[test_case(FileSystemImplementation::Local; "local_helper")]
#[test_case(FileSystemImplementation::Remote; "remote_helper")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_tree_review_is_one_shot_and_keeps_session_write_policy(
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
    let denied = review(context.file_system.agent_fs(request(cwd.clone())?).await?)?;
    assert!(matches!(denied.await?, AgentFsResult::Error(_)));
    assert_eq!(std::fs::read(&sentinel)?, b"reviewed");
    let granted = review(context.file_system.agent_fs(request(root)?).await?)?;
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
    use std::os::fd::AsRawFd;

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
        },
        sandbox: FileSystemSandboxContext::from_permission_profile(
            PermissionProfile::Disabled,
            PathUri::from_host_native_path(tmp.path())?,
        ),
        session_id: SessionId::new(),
    };
    let fs = std::sync::Arc::clone(&context.file_system);
    let reader = tokio::spawn(async move { fs.agent_fs(request).await });
    // ENXIO until the executor has opened the other end. Holding this
    // writer without sending bytes then leaves the consumer blocked.
    let writer = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            match openat(
                CWD,
                &fifo,
                OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Err(rustix::io::Errno::NXIO) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await
                }
                result => break result,
            }
        }
    })
    .await??;
    reader.abort();
    assert!(matches!(reader.await, Err(err) if err.is_cancelled()));
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut descriptor = libc::pollfd {
            fd: writer.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        // SAFETY: poll borrows exactly one pollfd and its owned fd stays live.
        let ready = unsafe { libc::poll(&mut descriptor, 1, 5_000) };
        if ready == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        assert_ne!(
            descriptor.revents & (libc::POLLERR | libc::POLLHUP),
            0,
            "cancelled operation retained the FIFO reader"
        );
        Ok(())
    })
    .await??;
    Ok(())
}
