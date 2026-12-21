use super::*;
use pretty_assertions::assert_eq;
use tempfile::tempdir;

#[cfg(unix)]
#[test]
fn mkdir_reports_first_created_operand_without_normalizing_it() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;

    let dir = tempdir()?;
    fs::create_dir_all(dir.path().join("real/child"))?;
    symlink("real/child", dir.path().join("link"))?;
    let mkdir = |path: &str| {
        execute(
            dir.path(),
            &AgentFsOp::Mkdir {
                path: path.to_owned(),
                recursive: true,
                mode: None,
            },
        )
    };
    for (path, first) in [
        ("./link/../new//child", "./link/../new/"),
        ("./one/", "./one/"),
        ("two/./three", "two"),
    ] {
        assert_eq!(mkdir(path)?, Some(first.to_owned()));
        assert_eq!(mkdir(path)?, None);
    }
    assert!(dir.path().join("real/new/child").is_dir());
    assert!(!dir.path().join("new").exists());
    symlink("absent", dir.path().join("dangling"))?;
    assert_eq!(
        mkdir("dangling").unwrap_err().source.raw_os_error(),
        Some(libc::ENOENT)
    );
    assert_eq!(
        mkdir("dangling/sub").unwrap_err().source.raw_os_error(),
        Some(libc::ENOTDIR)
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn copy_preserves_same_inode_and_follows_both_links() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;

    let dir = tempdir()?;
    let src = dir.path().join("bytes");
    fs::write(&src, [0xff, 0, 0x80])?;
    fs::set_permissions(&src, fs::Permissions::from_mode(0o751))?;
    symlink("bytes", dir.path().join("source"))?;
    fs::hard_link(&src, dir.path().join("alias"))?;
    symlink("created", dir.path().join("destination"))?;
    for dest in ["alias", "destination"] {
        execute(
            dir.path(),
            &AgentFsOp::CopyFile {
                src: "source".into(),
                dest: dest.into(),
            },
        )?;
    }
    let created = dir.path().join("created");
    assert_eq!(fs::read(&src)?, [0xff, 0, 0x80]);
    assert_eq!(fs::read(&created)?, [0xff, 0, 0x80]);
    assert_eq!(fs::metadata(created)?.permissions().mode() & 0o777, 0o751);
    assert!(dir.path().join("destination").is_symlink());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn copy_uses_procfs_stat_size_even_when_read_returns_bytes() -> anyhow::Result<()> {
    let source = "/proc/version";
    assert!(!fs::read(source)?.is_empty());
    let dir = tempdir()?;
    fs::write(dir.path().join("dest"), b"old")?;
    execute(
        dir.path(),
        &AgentFsOp::CopyFile {
            src: source.into(),
            dest: "dest".into(),
        },
    )?;
    assert!(fs::read(dir.path().join("dest"))?.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn mkdir_applies_mode_when_provided() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir()?;
    let result = execute(
        temp.path(),
        &AgentFsOp::Mkdir {
            path: "nested/secret".to_string(),
            recursive: true,
            mode: Some(0o700),
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(result.as_deref(), Some("nested"));
    let mode = std::fs::metadata(temp.path().join("nested/secret"))?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
    Ok(())
}

#[cfg(unix)]
#[test]
fn write_file_applies_mode_on_create_and_overwrite() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempdir()?;
    let created = temp.path().join("secret");
    execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "secret".to_string(),
            data: "initial".to_string(),
            flag: AgentFsWriteFlag::W,
            mode: Some(0o600),
            encoding: None,
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(fs::read_to_string(&created)?, "initial");
    assert_eq!(fs::metadata(&created)?.permissions().mode() & 0o777, 0o600);

    // Overwriting with an explicit mode updates permissions.
    execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "secret".to_string(),
            data: "updated".to_string(),
            flag: AgentFsWriteFlag::W,
            mode: Some(0o640),
            encoding: None,
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(fs::read_to_string(&created)?, "updated");
    assert_eq!(fs::metadata(&created)?.permissions().mode() & 0o777, 0o640);

    // Overwriting without mode preserves existing permissions.
    execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "secret".to_string(),
            data: "preserved".to_string(),
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: None,
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(fs::read_to_string(&created)?, "preserved");
    assert_eq!(fs::metadata(&created)?.permissions().mode() & 0o777, 0o640);

    // Exclusive create applies mode.
    let exclusive = temp.path().join("exclusive");
    execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "exclusive".to_string(),
            data: "only-new".to_string(),
            flag: AgentFsWriteFlag::Wx,
            mode: Some(0o600),
            encoding: None,
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(fs::read_to_string(&exclusive)?, "only-new");
    assert_eq!(
        fs::metadata(&exclusive)?.permissions().mode() & 0o777,
        0o600
    );
    Ok(())
}

#[test]
fn write_file_decodes_base64_and_rejects_invalid_base64() -> anyhow::Result<()> {
    let temp = tempdir()?;
    let target = temp.path().join("bin.dat");
    let raw = [0u8, 1, 2, 254, 255];
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw);
    execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "bin.dat".to_string(),
            data: encoded,
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: Some(codex_file_system::AgentFsEncoding::Base64),
        },
    )
    .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    assert_eq!(fs::read(&target)?, raw);

    let err = execute(
        temp.path(),
        &AgentFsOp::WriteFile {
            path: "bad.dat".to_string(),
            data: "!!!not-base64!!!".to_string(),
            flag: AgentFsWriteFlag::W,
            mode: None,
            encoding: Some(codex_file_system::AgentFsEncoding::Base64),
        },
    )
    .expect_err("invalid base64 must fail");
    let msg = format!("{err:?}");
    assert!(msg.contains("invalid base64"), "{msg}");
    Ok(())
}
