use super::ProtectedHome;
use super::Removal;
use super::RemovalRoots;
use super::prepare;
use pretty_assertions::assert_eq;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::path::Path;

fn roots(home: &Path, tmp: &Path) -> RemovalRoots {
    RemovalRoots {
        home: ProtectedHome::capture(home).map_err(|e| e.to_string()),
        session_tmp: tmp.to_owned(),
    }
}

#[test]
fn final_component_and_force_match_node() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let cwd = fixture.path().join("work");
    fs::create_dir_all(cwd.join("dir/child"))?;
    fs::write(cwd.join("file"), "keep")?;
    symlink("dir", cwd.join("link"))?;
    let trusted = roots(fixture.path(), &cwd);
    let rm =
        |path: &str, recursive, force| prepare(&cwd, Some(&trusted), path, recursive, force, || {});
    assert_eq!(
        rm("link/", false, true).unwrap_err().source.raw_os_error(),
        Some(libc::EISDIR)
    );
    assert_eq!(
        rm("file/", true, true).unwrap_err().source.raw_os_error(),
        Some(libc::ENOTDIR)
    );
    assert_eq!(
        rm("dir/.", true, true).unwrap_err().source.raw_os_error(),
        Some(libc::EINVAL)
    );
    assert!(matches!(rm("link/", true, false)?, Removal::Done));
    assert!(cwd.join("link").is_symlink());
    assert!(cwd.join("dir/child").is_dir());
    assert!(matches!(rm("link", true, false)?, Removal::Done));
    fs::set_permissions(cwd.join("dir/child"), fs::Permissions::from_mode(0o0))?;
    assert!(matches!(rm("dir/child", true, false)?, Removal::Done));
    fs::create_dir(cwd.join("dir/child"))?;
    #[cfg(target_vendor = "apple")]
    {
        assert_eq!(
            rm("dir/child/..", true, false)
                .unwrap_err()
                .source
                .raw_os_error(),
            Some(libc::EINVAL)
        );
        assert!(cwd.join("dir/child").is_dir());
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        assert!(matches!(rm("dir/child/..", true, false)?, Removal::Done));
        assert!(!cwd.join("dir/child").exists());
    }
    assert!(cwd.join("dir").is_dir());
    fs::create_dir(cwd.join("dir/unsearchable"))?;
    fs::set_permissions(
        cwd.join("dir/unsearchable"),
        fs::Permissions::from_mode(0o0),
    )?;
    assert!(matches!(rm("dir//", true, false)?, Removal::Done));
    assert!(matches!(rm("", true, true)?, Removal::Done));
    assert_eq!(
        rm("", true, false).unwrap_err().source.raw_os_error(),
        Some(libc::ENOENT)
    );
    let target = cwd.join("padded");
    let protected_child = target.join("name_exceeds_path_max");
    fs::create_dir(&target)?;
    fs::write(&protected_child, "keep")?;
    let extra = (libc::PATH_MAX as usize - target.as_os_str().len() - 2) / 2;
    let padded = format!("{}/{}padded", cwd.display(), "./".repeat(extra));
    assert_eq!(
        rm(&padded, true, true).unwrap_err().source.raw_os_error(),
        Some(libc::ENAMETOOLONG)
    );
    assert_eq!(fs::read(protected_child)?, b"keep");
    assert_eq!(fs::read(cwd.join("file"))?, b"keep");
    Ok(())
}

#[test]
fn rejects_home_root_and_aliases_before_mutation() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let home = fixture.path().join("users/home");
    let cwd = home.join("project");
    fs::create_dir_all(&cwd)?;
    fs::write(home.join("keep"), "home")?;
    symlink(&home, cwd.join("alias"))?;
    let trusted = roots(&home, &cwd);
    for target in ["/", "..", "../..", "alias/", "alias/project/.."] {
        assert_eq!(
            prepare(&cwd, Some(&trusted), target, true, true, || {})
                .unwrap_err()
                .source
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }
    fs::create_dir(cwd.join("local"))?;
    let unavailable = roots(&home.join("absent"), &cwd);
    assert_eq!(
        prepare(&cwd, Some(&unavailable), "local", true, true, || {})
            .unwrap_err()
            .source
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(cwd.join("local").is_dir());
    assert!(cwd.join("alias").is_symlink());
    assert!(matches!(
        prepare(&cwd, Some(&unavailable), "alias", true, false, || {})?,
        Removal::Done
    ));
    fs::write(cwd.join("ordinary"), "data")?;
    assert!(matches!(
        prepare(&cwd, None, "ordinary", false, false, || {})?,
        Removal::Done
    ));
    assert!(!cwd.join("ordinary").exists());
    assert_eq!(fs::read(home.join("keep"))?, b"home");
    Ok(())
}

#[test]
fn reviews_external_parent_aliases_and_pins_the_directory() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let home = fixture.path();
    let cwd = home.join("project");
    let outside = home.join("project-old");
    let temp = home.join("session");
    fs::create_dir_all(outside.join("tree"))?;
    fs::create_dir_all(&cwd)?;
    fs::create_dir_all(temp.join("local"))?;
    symlink(&outside, cwd.join("alias"))?;
    symlink(&outside, temp.join("local/link"))?;
    fs::write(outside.join("tree/file"), "original")?;
    let trusted = roots(home, &temp);
    let rm = |path: &str| prepare(&cwd, Some(&trusted), path, true, false, || {});
    assert!(matches!(rm("../session/local")?, Removal::Done));
    let Removal::Review { path, tree } = rm("alias/tree")? else {
        panic!("external tree requires review");
    };
    assert_eq!(path, fs::canonicalize(outside.join("tree"))?);
    fs::rename(outside.join("tree"), outside.join("moved"))?;
    fs::create_dir(outside.join("tree"))?;
    fs::write(outside.join("tree/file"), "replacement")?;
    assert_eq!(
        tree.remove(&ProtectedHome::capture(home)?, || {})
            .unwrap_err()
            .source
            .raw_os_error(),
        Some(libc::ESTALE)
    );
    assert_eq!(fs::read(outside.join("tree/file"))?, b"replacement");
    assert_eq!(fs::read(outside.join("moved/file"))?, b"original");

    let Removal::Review { tree, .. } = rm("alias/tree")? else {
        panic!("external tree requires review");
    };
    let refreshed_home = ProtectedHome::capture(&outside.join("tree"))?;
    assert_eq!(
        tree.remove(&refreshed_home, || {})
            .unwrap_err()
            .source
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(outside.join("tree/file"))?, b"replacement");
    let Removal::Review { tree, .. } = rm("alias/tree")? else {
        panic!("external tree requires review");
    };
    tree.remove(&ProtectedHome::capture(home)?, || {})?;
    assert!(!outside.join("tree").exists());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn same_device_mount_requires_review_and_stops_enclosing_walk() -> anyhow::Result<()> {
    use std::process::Command;

    const PARENT_NAMESPACE: &str = "CODEX_TEST_AGENT_RM_PARENT_NAMESPACE";
    let namespace = fs::read_link("/proc/self/ns/mnt")?;
    if let Some(parent) = std::env::var_os(PARENT_NAMESPACE) {
        assert_ne!(Path::new(&parent), namespace);
        let fixture = tempfile::tempdir()?;
        let home = fixture.path();
        let cwd = home.join("work");
        let cache = cwd.join("tree/cache");
        let volume = home.join("physical/volume");
        fs::create_dir_all(&cache)?;
        fs::create_dir_all(volume.join("live"))?;
        fs::write(cwd.join("tree/ordinary"), "remove")?;
        fs::write(volume.join("live/data"), "keep")?;
        let mount = Command::new("mount")
            .arg("--bind")
            .arg(&volume)
            .arg(&cache)
            .output()?;
        assert!(mount.status.success(), "{mount:?}");
        let bind_home = roots(&cache.join("live"), &cwd);
        // Mask home after snapshot acquisition. The helper sees an unrelated
        // empty directory, but the physical ancestor and alias remain protected.
        let mask = Command::new("mount")
            .args(["-t", "tmpfs", "tmpfs"])
            .arg(&cache)
            .output()?;
        assert!(mask.status.success(), "{mask:?}");
        fs::create_dir(cache.join("live"))?;
        assert_eq!(
            prepare(&cwd, Some(&bind_home), "tree/cache/live", true, true, || {})
                .unwrap_err()
                .source
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            prepare(&cwd, Some(&bind_home), "../physical", true, true, || {})
                .unwrap_err()
                .source
                .kind(),
            io::ErrorKind::PermissionDenied,
        );
        assert_eq!(
            prepare(
                &cwd,
                Some(&bind_home),
                "../physical/volume/live",
                true,
                true,
                || {}
            )
            .unwrap_err()
            .source
            .kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::create_dir(cwd.join("local"))?;
        assert!(matches!(
            prepare(&cwd, Some(&bind_home), "local", true, true, || {})?,
            Removal::Done
        ));
        let unmask = Command::new("umount").arg(&cache).output()?;
        assert!(unmask.status.success(), "{unmask:?}");
        let trusted = roots(home, &cwd);
        let rm = |path| prepare(&cwd, Some(&trusted), path, true, true, || {});
        assert!(matches!(rm("tree/cache/live")?, Removal::Review { .. }));
        assert_eq!(
            rm("tree").unwrap_err().source.raw_os_error(),
            Some(libc::EBUSY)
        );
        assert!(!cwd.join("tree/ordinary").exists());
        assert_eq!(fs::read(volume.join("live/data"))?, b"keep");
        assert!(matches!(
            prepare(&cache, Some(&trusted), "live", true, false, || {})?,
            Removal::Done
        ));
        assert!(!volume.join("live").exists());
        let unmount = Command::new("umount").arg(&cache).output()?;
        assert!(unmount.status.success(), "{unmount:?}");
        return Ok(());
    }
    let fixture = tempfile::tempdir()?;
    let child = Command::new("unshare")
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "--propagation",
            "private",
            "--",
        ])
        .arg(std::env::current_exe()?)
        .args([
            "--exact",
            "agent_fs_rm::tests::same_device_mount_requires_review_and_stops_enclosing_walk",
            "--nocapture",
        ])
        .env(PARENT_NAMESPACE, namespace)
        .env("TMPDIR", fixture.path())
        .env("LC_ALL", "C")
        .output();
    if let Err(e) = &child
        && e.kind() == io::ErrorKind::NotFound
    {
        eprintln!("skipping bind-mount check: unshare unavailable");
        return Ok(());
    }
    let child = child?;
    let stderr = String::from_utf8_lossy(&child.stderr);
    if stderr.starts_with("unshare:")
        && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied"))
    {
        eprintln!("skipping bind-mount check: {stderr}");
        return Ok(());
    }
    assert!(
        child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed;"),
        "{child:?}"
    );
    Ok(())
}
