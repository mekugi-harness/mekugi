use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use crate::agent_fs_error::Failure;
use base64::Engine as _;
use codex_file_system::AgentFsEncoding;
use codex_file_system::AgentFsOp;
use codex_file_system::AgentFsWriteFlag;

// Joining "" would address the cwd. Node passes the empty path to the OS.
pub(super) fn resolve(cwd: &Path, path: &str) -> PathBuf {
    if path.is_empty() {
        PathBuf::new()
    } else {
        cwd.join(path)
    }
}

pub(super) fn open_write(
    cwd: &Path,
    path: &str,
    flag: AgentFsWriteFlag,
    mode: Option<u32>,
) -> Result<File, Failure> {
    let mut options = OpenOptions::new();
    options.write(true);
    match flag {
        AgentFsWriteFlag::W => options.create(true).truncate(true),
        AgentFsWriteFlag::Wx => options.create_new(true),
    };
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    let file = options
        .open(resolve(cwd, path))
        .map_err(|e| Failure::at(e, "open", Some(path), None))?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        // Apply mode explicitly via fchmod so overwriting an existing file and
        // creating under a restrictive umask both result in the requested mode.
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| Failure::at(e, "chmod", Some(path), None))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(file)
}

pub(crate) fn execute(cwd: &Path, op: &AgentFsOp) -> Result<Option<String>, Failure> {
    match op {
        AgentFsOp::ReadFile { .. } => unreachable!("reads are dispatched to the helper stream"),
        AgentFsOp::WriteFile {
            path,
            data,
            flag,
            mode,
            encoding,
        } => {
            let bytes: std::borrow::Cow<'_, [u8]> = match encoding {
                Some(AgentFsEncoding::Base64) => std::borrow::Cow::Owned(
                    decode_base64(data).map_err(|e| Failure::at(e, "write", Some(path), None))?,
                ),
                Some(AgentFsEncoding::Utf8) | None => std::borrow::Cow::Borrowed(data.as_bytes()),
            };
            let mut file = open_write(cwd, path, *flag, *mode)?;
            file.write_all(&bytes)
                .map_err(|e| Failure::at(e, "write", None, None))?;
            #[cfg(unix)]
            close_file(file).map_err(|e| Failure::at(e, "close", None, None))?;
        }
        AgentFsOp::CopyFile { src, dest } => copy_file(&resolve(cwd, src), &resolve(cwd, dest))
            .map_err(|e| Failure::at(e, "copyfile", Some(src), Some(dest)))?,
        AgentFsOp::Rename { old_path, new_path } => {
            fs::rename(resolve(cwd, old_path), resolve(cwd, new_path))
                .map_err(|e| Failure::at(e, "rename", Some(old_path), Some(new_path)))?;
        }
        AgentFsOp::Chmod { path, mode } => {
            let target = resolve(cwd, path);
            let fail = |e| Failure::at(e, "chmod", Some(path), None);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(target, fs::Permissions::from_mode(*mode)).map_err(fail)?;
            }
            #[cfg(not(unix))]
            {
                let mut permissions = fs::metadata(&target).map_err(fail)?.permissions();
                permissions.set_readonly(mode & 0o200 == 0);
                fs::set_permissions(target, permissions).map_err(fail)?;
            }
        }
        AgentFsOp::Mkdir {
            path,
            recursive,
            mode,
        } => {
            let result = if *recursive {
                mkdir_recursive(cwd, path, *mode)
            } else {
                create_dir_with_mode(&resolve(cwd, path), *mode).map(|()| None)
            };
            return result.map_err(|e| Failure::at(e, "mkdir", Some(path), None));
        }
        AgentFsOp::Rm { .. } => unreachable!("rm is routed to the removal owner"),
    }
    Ok(None)
}

fn create_dir_with_mode(target: &Path, mode: Option<u32>) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder.create(target)
}

fn mkdir_recursive(cwd: &Path, path: &str, mode: Option<u32>) -> io::Result<Option<String>> {
    let mut pending = vec![path];
    let mut first = None;
    while let Some(name) = pending.pop() {
        let target = resolve(cwd, name);
        match create_dir_with_mode(&target, mode) {
            Ok(()) => {
                first.get_or_insert_with(|| name.to_owned());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Node peels one separator at a time and returns the spelling
                // passed to the first successful mkdir, including "./" or "/".
                let Some((parent, _)) = name.rsplit_once(std::path::is_separator) else {
                    return Err(err);
                };
                if parent.is_empty() {
                    return Err(err);
                }
                pending.push(name);
                pending.push(parent);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => match fs::metadata(target) {
                Ok(metadata) if metadata.is_dir() => {}
                #[cfg(unix)]
                _ if !pending.is_empty() => {
                    return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
                }
                Ok(_) => return Err(err),
                Err(err) => return Err(err),
            },
            Err(err) => return Err(err),
        }
    }
    Ok(first)
}

#[cfg(unix)]
fn copy_file(src: &Path, dest: &Path) -> io::Result<()> {
    use std::fs::FileTimes;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::fchown;

    let mut reader = File::open(src)?;
    let source = reader.metadata()?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(source.mode())
        .open(dest)?;
    let copy = (|| -> io::Result<()> {
        let destination = writer.metadata()?;
        if (source.dev(), source.ino()) == (destination.dev(), destination.ino()) {
            return Ok(());
        }
        // Ceph can deny a redundant truncate of a new read-only file.
        if let Err(err) = writer.set_len(0)
            && !(err.raw_os_error() == Some(libc::EACCES) && destination.len() == 0)
        {
            return Err(err);
        }
        // Like libuv, preserve timestamps and ownership on a best-effort basis.
        let _ = writer.set_times(
            FileTimes::new()
                .set_accessed(source.accessed()?)
                .set_modified(source.modified()?),
        );
        let _ = fchown(&writer, Some(source.uid()), Some(source.gid()));
        if let Err(err) = writer.set_permissions(source.permissions()) {
            #[cfg(target_os = "linux")]
            let ignore = err.raw_os_error() == Some(libc::EPERM)
                && rustix::fs::fstatfs(&writer).is_ok_and(|stat| {
                    // libuv treats chmod as ineffectual on SMB, SMB2 and CIFS.
                    matches!(stat.f_type as u32, 0x517b | 0xfe53_4d42 | 0xff53_4d42)
                });
            #[cfg(not(target_os = "linux"))]
            let ignore = false;
            if !ignore {
                return Err(err);
            }
        }
        // libuv copies the initial stat size even for readable procfs files.
        io::copy(&mut (&mut reader).take(source.len()), &mut writer)?;
        Ok(())
    })();
    let result = copy.and(close_file(reader)).and(close_file(writer));
    if result.is_err() {
        // libuv unlinks the destination entry on failure after opening it.
        let _ = fs::remove_file(dest);
    }
    result
}

#[cfg(unix)]
pub(super) fn close_file(file: File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;

    // SAFETY: into_raw_fd transfers sole ownership. Do not retry close.
    if unsafe { libc::close(file.into_raw_fd()) } == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EINTR | libc::EINPROGRESS) => Ok(()),
        _ => Err(err),
    }
}

#[cfg(not(unix))]
fn copy_file(src: &Path, dest: &Path) -> io::Result<()> {
    fs::copy(src, dest).map(|_| ())
}

#[cfg(test)]
#[path = "agent_fs_ops_tests.rs"]
mod tests;

pub(crate) fn decode_base64(data: &str) -> io::Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid base64 data: {err}"),
            )
        })
}
