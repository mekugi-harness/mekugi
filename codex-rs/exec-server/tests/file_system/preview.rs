use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::symlink;

use anyhow::Context;
use anyhow::Result;
use codex_file_system::FileSystemSandboxContext;
use codex_file_system::PreviewEntry;
use codex_file_system::PreviewEntryKind;
use codex_file_system::PreviewEntryRequest;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use test_case::test_case;

use crate::support::FileSystemImplementation;
use crate::support::create_file_system_context;

#[test_case(FileSystemImplementation::Local; "local")]
#[test_case(FileSystemImplementation::Remote; "remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_entry_preserves_raw_baseline_without_following_links(
    implementation: FileSystemImplementation,
) -> Result<()> {
    let ctx = create_file_system_context(implementation).await?;
    let tmp = tempfile::tempdir()?;
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::Disabled,
        PathUri::from_host_native_path(tmp.path())?,
    );
    let probe = |name: &str, contents, max_bytes| {
        ctx.file_system.preview_entry(PreviewEntryRequest {
            path: name.to_owned(),
            sandbox: sandbox.clone(),
            session_id: None,
            contents,
            max_bytes,
        })
    };
    fs::write(tmp.path().join("file"), [0, 255])?;
    symlink("file", tmp.path().join("link"))?;
    fs::create_dir(tmp.path().join("tree"))?;
    fs::write(tmp.path().join("tree/leaf"), b"")?;

    let file = probe("file", true, 2).await?.context("file baseline")?;
    let meta = fs::metadata(tmp.path().join("file"))?;
    assert_eq!(file.identity, Some((meta.dev(), meta.ino())));
    assert_eq!(file.size, 2);
    assert_eq!(file.bytes.as_deref(), Some([0, 255].as_slice()));
    let mut wire = serde_json::to_value(&file)?;
    assert_eq!(wire["dataBase64"], "AP8=");
    assert!(wire.get("bytes").is_none());
    assert_eq!(serde_json::from_value::<PreviewEntry>(wire.clone())?, file);
    wire["dataBase64"] = "AP8".into();
    assert!(serde_json::from_value::<PreviewEntry>(wire).is_err());
    assert!(file.writable && file.chmodable && file.entry_writable);
    assert!(probe("file", true, 1).await?.is_none());
    #[cfg(target_os = "linux")]
    {
        let proc = probe("/proc/version", true, 4096)
            .await?
            .context("procfs baseline")?;
        assert_eq!(proc.size, 0);
        assert_eq!(
            proc.bytes.as_deref(),
            Some(fs::read("/proc/version")?.as_slice())
        );
    }

    let link = probe("link", false, 0).await?.context("link metadata")?;
    assert_eq!(link.kind, PreviewEntryKind::Symlink);
    assert_eq!(link.link, None);
    let link = probe("link", true, 32).await?.context("link contents")?;
    assert_eq!(link.link.as_deref(), Some("file"));
    assert_eq!(link.bytes, None);
    let mut wire = serde_json::to_value(&link)?;
    assert_eq!(
        wire.as_object_mut()
            .context("entry object")?
            .remove("dataBase64"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(serde_json::from_value::<PreviewEntry>(wire)?, link);

    let tree = probe("tree", true, 256).await?.context("directory")?;
    assert!(tree.local_tree);
    assert_eq!(
        tree.children.as_deref(),
        Some(["leaf".to_owned()].as_slice())
    );
    assert!(probe("tree", true, 1).await?.is_none());
    let new = probe("virtual/file", false, 0)
        .await?
        .context("missing entry")?;
    assert_eq!(new.kind, PreviewEntryKind::Missing);
    assert!(new.writable && !tmp.path().join("virtual").exists());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_entry_keeps_the_turns_permissions_on_protected_and_missing_paths() -> Result<()> {
    let ctx = create_file_system_context(FileSystemImplementation::Local).await?;
    // Exercise the trusted system alias even when TMPDIR is canonical on macOS.
    let tmp = tempfile::tempdir_in("/tmp")?;
    let cwd = tmp.path().join("workspace");
    fs::create_dir_all(cwd.join(".git"))?;
    fs::write(cwd.join(".git/config"), b"protected")?;
    fs::write(tmp.path().join("external"), b"outside")?;
    fs::write(cwd.join("ordinary"), b"allowed")?;
    fs::create_dir(cwd.join("denied"))?;
    fs::write(cwd.join("masked.data"), b"hidden")?;
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::from_runtime_permissions(
            &FileSystemSandboxPolicy::restricted(vec![
                FileSystemSandboxEntry::new(
                    PathUri::from_host_native_path(&cwd)?.into(),
                    FileSystemAccessMode::Write,
                ),
                FileSystemSandboxEntry::new(
                    PathUri::from_host_native_path(cwd.join("denied"))?.into(),
                    FileSystemAccessMode::Deny,
                ),
                FileSystemSandboxEntry::new(
                    FileSystemPath::GlobPattern {
                        pattern: "*.data".to_owned(),
                    },
                    FileSystemAccessMode::Deny,
                ),
            ]),
            NetworkSandboxPolicy::Restricted,
        ),
        PathUri::from_host_native_path(&cwd)?,
    );
    let probe = |name: String| {
        ctx.file_system.preview_entry(PreviewEntryRequest {
            path: name,
            sandbox: sandbox.clone(),
            session_id: None,
            contents: true,
            max_bytes: 128,
        })
    };
    let ordinary = probe("ordinary".into()).await?.context("ordinary file")?;
    assert!(ordinary.writable && ordinary.entry_writable && ordinary.chmodable);
    for masked in ["denied", "masked.data", "missing.data"] {
        let canonical = cwd.canonicalize()?.join(masked);
        assert!(
            probe(canonical.to_string_lossy().into_owned())
                .await?
                .is_none(),
            "{masked}"
        );
    }
    let protected = probe(".git/config".into())
        .await?
        .context("protected file")?;
    assert!(!protected.writable && !protected.entry_writable && !protected.chmodable);
    let new = probe(".git/virtual/leaf".into())
        .await?
        .context("missing protected file")?;
    assert!(!new.writable && !new.entry_writable);
    assert!(
        probe(tmp.path().join("external").to_string_lossy().into_owned())
            .await?
            .is_none()
    );
    Ok(())
}
