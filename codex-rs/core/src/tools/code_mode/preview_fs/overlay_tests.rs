use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;

use codex_code_mode::CodeModePreviewFs;
use codex_exec_server::ExecServerRuntimeOptions;
use codex_exec_server::LocalFileSystem;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::protocol::NetworkSandboxPolicy;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

use super::*;
use crate::tools::code_mode::preview_fs::Overlay;
use crate::tools::code_mode::preview_fs::PreviewImage;

fn baseline(cwd: &Path) -> anyhow::Result<Arc<Baseline>> {
    let program = codex_utils_cargo_bin::cargo_bin("mekugi-app-server")?;
    let fs = LocalFileSystem::with_runtime_paths(ExecServerRuntimeOptions::new(program, None)?);
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::Disabled,
        PathUri::from_host_native_path(cwd)?,
    );
    Ok(Arc::new(Baseline::with_executor(
        Some((Arc::new(fs), sandbox)),
        SessionId::new(),
    )))
}

#[allow(clippy::expect_used)]
async fn call(overlay: &mut Overlay, op: Value) -> Value {
    overlay
        .apply(op)
        .await
        .expect("replay result")
        .expect("available fs operation")
}

#[tokio::test]
async fn revisions_share_exact_baselines_but_never_share_writes() -> anyhow::Result<()> {
    let cwd = tempfile::tempdir()?;
    fs::create_dir_all(cwd.path().join("target/sub"))?;
    symlink("target/sub", cwd.path().join("via"))?;
    let original = cwd.path().join("target/file");
    fs::write(&original, [0xff, 0, b'x'])?;
    fs::hard_link(&original, cwd.path().join("alias"))?;
    fs::set_permissions(&original, fs::Permissions::from_mode(0o751))?;
    let inputs = baseline(cwd.path())?;
    let mut first = Overlay::new(Arc::clone(&inputs));
    let read = json!({"op":"readFile","path":"via/../file"});
    assert_eq!(
        call(&mut first, read.clone()).await,
        json!({"value":"�\0x"})
    );
    assert_eq!(
        call(
            &mut first,
            json!({"op":"copyFile","src":"via/../file","dest":"copy"})
        )
        .await,
        json!({"value":null})
    );
    assert_eq!(
        call(&mut first, json!({"op":"chmod","path":"copy","mode":0o640})).await,
        json!({"value":null})
    );
    let changes = first.changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "copy");
    assert_eq!(changes[0].before, PreviewImage::Missing);
    assert_eq!(
        changes[0].after,
        PreviewImage::File {
            bytes: Arc::from([0xff, 0, b'x']),
            mode: 0o640
        }
    );
    assert!(!cwd.path().join("copy").exists());

    fs::write(&original, "outside edit")?;
    let mut second = Overlay::new(inputs);
    assert_eq!(call(&mut second, read).await, json!({"value":"�\0x"}));
    assert_eq!(
        call(&mut second, json!({"op":"readFile","path":"alias"})).await,
        json!({"value":"�\0x"})
    );
    assert_eq!(
        call(&mut second, json!({"op":"readFile","path":"copy"})).await["error"]["code"],
        "ENOENT"
    );
    assert!(second.changes().is_empty());
    Ok(())
}

#[tokio::test]
async fn virtual_tree_moves_and_removal_leave_no_workspace_entries() -> anyhow::Result<()> {
    let cwd = tempfile::tempdir()?;
    let mut overlay = Overlay::new(baseline(cwd.path())?);
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"mkdir","path":"./a/b","recursive":true})
        )
        .await,
        json!({"value":"./a"})
    );
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"writeFile","path":"a/b/f","flag":"wx","data":"new"})
        )
        .await,
        json!({"value":null})
    );
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"rename","oldPath":"a","newPath":"moved"})
        )
        .await,
        json!({"value":null})
    );
    assert_eq!(
        call(&mut overlay, json!({"op":"readFile","path":"moved/b/f"})).await,
        json!({"value":"new"})
    );
    assert_eq!(
        overlay
            .changes()
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["moved", "moved/b", "moved/b/f"]
    );
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"rm","path":"moved","recursive":true,"force":false})
        )
        .await,
        json!({"value":null})
    );
    assert!(overlay.changes().is_empty());
    assert_eq!(fs::read_dir(cwd.path())?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn trailing_slash_removal_preserves_the_directory_link_and_its_contents() -> anyhow::Result<()>
{
    let cwd = tempfile::tempdir()?;
    fs::create_dir(cwd.path().join("target"))?;
    fs::write(cwd.path().join("target/leaf"), "kept")?;
    symlink("target", cwd.path().join("link"))?;
    let mut overlay = Overlay::new(baseline(cwd.path())?);
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"rm","path":"link/","recursive":true,"force":false})
        )
        .await,
        json!({"value":null})
    );
    assert_eq!(
        call(&mut overlay, json!({"op":"readFile","path":"link/leaf"})).await,
        json!({"value":"kept"})
    );
    assert!(overlay.changes().is_empty());
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"mkdir","path":"link/","recursive":true})
        )
        .await,
        json!({"value":null})
    );
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"mkdir","path":"link/new","recursive":true})
        )
        .await,
        json!({"value":"link/new"})
    );
    assert_eq!(overlay.changes()[0].path, "target/new");
    Ok(())
}

#[tokio::test]
async fn shared_file_buffers_cannot_expand_the_logical_draft_budget() -> anyhow::Result<()> {
    let cwd = tempfile::tempdir()?;
    let data = vec![b'x'; MAX_BYTES / 2 + 1];
    fs::write(cwd.path().join("source"), &data)?;
    let mut overlay = Overlay::new(baseline(cwd.path())?);
    let copy = |dest| json!({"op":"copyFile","src":"source","dest":dest});
    assert_eq!(
        call(&mut overlay, copy("first")).await,
        json!({"value":null})
    );
    assert_eq!(
        call(&mut overlay, copy("first")).await,
        json!({"value":null})
    );
    assert_eq!(overlay.apply(copy("second")).await, Ok(None));
    assert_eq!(
        overlay
            .changes()
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["first"]
    );

    fs::write(cwd.path().join("a"), [])?;
    fs::set_permissions(cwd.path().join("a"), fs::Permissions::from_mode(0o644))?;
    fs::hard_link(cwd.path().join("a"), cwd.path().join("b"))?;
    let mut links = Overlay::new(baseline(cwd.path())?);
    for (path, mode) in [("a", 0o600), ("b", 0o640)] {
        assert_eq!(
            call(&mut links, json!({"op":"chmod","path":path,"mode":mode})).await,
            json!({"value":null})
        );
    }
    assert_eq!(links.apply(copy("a")).await, Ok(None));
    assert_eq!(links.changes().len(), 2);
    assert_eq!(
        call(&mut links, json!({"op":"readFile","path":"a"})).await,
        json!({"value":""})
    );
    assert_eq!(
        call(&mut links, json!({"op":"readFile","path":"b"})).await,
        json!({"value":""})
    );
    Ok(())
}

#[tokio::test]
async fn unavailable_targets_do_not_replace_a_completed_draft() -> anyhow::Result<()> {
    let cwd = tempfile::tempdir()?;
    fs::create_dir(cwd.path().join("private"))?;
    fs::write(cwd.path().join("private/secret"), "not preview data")?;
    symlink("private/secret", cwd.path().join("follow"))?;
    symlink("missing", cwd.path().join("dangling"))?;
    let program = codex_utils_cargo_bin::cargo_bin("mekugi-app-server")?;
    let linux_sandbox = cfg!(target_os = "linux").then(|| program.clone());
    let local_fs =
        LocalFileSystem::with_runtime_paths(ExecServerRuntimeOptions::new(program, linux_sandbox)?);
    let canonical_cwd = cwd.path().canonicalize()?;
    let sandbox = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::from_runtime_permissions(
            &FileSystemSandboxPolicy::restricted(vec![
                FileSystemSandboxEntry::new(
                    PathUri::from_host_native_path(&canonical_cwd)?.into(),
                    FileSystemAccessMode::Write,
                ),
                FileSystemSandboxEntry::new(
                    PathUri::from_host_native_path(canonical_cwd.join("private"))?.into(),
                    FileSystemAccessMode::Deny,
                ),
            ]),
            NetworkSandboxPolicy::Restricted,
        ),
        PathUri::from_host_native_path(&canonical_cwd)?,
    );
    let inputs = Arc::new(Baseline::with_executor(
        Some((Arc::new(local_fs), sandbox)),
        SessionId::new(),
    ));
    let mut overlay = Overlay::new(Arc::clone(&inputs));
    let write = |path, data, partial| json!({"op":"writeFile","path":path,"data":data,"flag":"w","partial":partial});
    call(&mut overlay, write("keep", "first", false)).await;
    assert_eq!(overlay.changes()[0].before_last_write, None);
    assert_eq!(overlay.apply(write("keep", "dr", true)).await, Ok(None));
    let change = overlay.changes().pop().expect("open write");
    assert!(
        matches!(change.before_last_write, Some(PreviewImage::File {bytes,..}) if &*bytes == b"first")
    );
    // A blocked partial write belongs to a fresh revision. An applied
    // synthetic write already ended the preceding replay.
    let mut overlay = Overlay::new(Arc::clone(&inputs));
    call(&mut overlay, write("keep", "first", false)).await;
    assert_eq!(
        call(
            &mut overlay,
            json!({"op":"writeFile","path":"dangling","data":"no","flag":"wx"})
        )
        .await["error"]["code"],
        "EEXIST"
    );
    assert_eq!(overlay.apply(write("follow", "no", true)).await, Ok(None));
    assert_eq!(overlay.changes().len(), 1);
    assert!(overlay.changes()[0].before_last_write.is_none());
    let cache = inputs.cache.lock().await;
    let secret = cwd.path().canonicalize()?.join("private/secret");
    assert!(
        cache
            .nodes
            .get(&secret)
            .and_then(Option::as_ref)
            .is_none_or(|node| node.facts.bytes.is_none())
    );
    assert!(!cwd.path().join("keep").exists());
    assert_eq!(fs::read(secret)?, b"not preview data");
    Ok(())
}

#[tokio::test]
async fn ignored_workspace_paths_are_previewed() -> anyhow::Result<()> {
    let cwd = tempfile::tempdir()?;
    fs::write(cwd.path().join(".gitignore"), "/.worktrees/\n")?;
    fs::write(cwd.path().join(".ignore"), "private\n")?;
    fs::create_dir_all(cwd.path().join(".worktrees/sub"))?;
    fs::write(cwd.path().join(".worktrees/sub/file.txt"), "before\n")?;
    fs::write(cwd.path().join("private"), "old\n")?;
    let inputs = baseline(cwd.path())?;
    let mut overlay = Overlay::new(inputs);
    call(
        &mut overlay,
        json!({"op":"writeFile","path":".worktrees/sub/file.txt","data":"after\n","flag":"w"}),
    )
    .await;
    call(
        &mut overlay,
        json!({"op":"writeFile","path":"private","data":"new\n","flag":"w"}),
    )
    .await;
    let paths: Vec<_> = overlay.changes().into_iter().map(|c| c.path).collect();
    assert_eq!(paths, vec![".worktrees/sub/file.txt", "private"]);
    Ok(())
}
