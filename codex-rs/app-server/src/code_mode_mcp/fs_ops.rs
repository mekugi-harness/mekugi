//! Host filesystem handler for `__mekugi_fs::call` inside the built-in Code Mode MCP server.

use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;

use base64::Engine as _;
use serde_json::Value;
use serde_json::json;

const MAX_READ_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Executes one `__mekugi_fs::call` JSON payload relative to `workdir`.
pub(crate) fn execute_fs_op(args: &Value, workdir: &Path) -> Result<Value, String> {
    let op = req_str(args, "op")?;
    match op {
        "readFile" => op_read_file(args, workdir),
        "writeFile" => op_write_file(args, workdir),
        "rename" => op_rename(args, workdir),
        "copyFile" => op_copy_file(args, workdir),
        "rm" => op_rm(args, workdir),
        "mkdir" => op_mkdir(args, workdir),
        "chmod" => op_chmod(args, workdir),
        "recordUnchanged" => Ok(json!({ "value": null })),
        other => Err(format!("unsupported fs op: {other}")),
    }
}

fn resolve_path(raw: &str, workdir: &Path) -> PathBuf {
    if raw.is_empty() {
        // Joining "" onto workdir would address workdir itself; pass empty path to the OS.
        return PathBuf::new();
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workdir.join(path)
    }
}

fn op_read_file(args: &Value, workdir: &Path) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let encoding = args.get("encoding").and_then(Value::as_str);
    let strict_utf8 = args
        .get("strictUtf8")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = resolve_path(raw_path, workdir);

    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(err) => return Ok(js_error("open", &err, Some(raw_path), None)),
    };
    if file.metadata().is_ok_and(|meta| meta.is_dir()) {
        return Ok(js_error(
            "read",
            &io::Error::from_raw_os_error(libc::EISDIR),
            Some(raw_path),
            None,
        ));
    }
    let mut bytes = Vec::new();
    if let Err(err) = io::Read::by_ref(&mut file)
        .take(MAX_READ_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
    {
        return Ok(js_error("read", &err, Some(raw_path), None));
    }
    if bytes.len() as u64 > MAX_READ_FILE_BYTES {
        return Ok(json!({
            "error": {
                "code": "EFBIG",
                "syscall": "read",
                "path": raw_path,
                "message": format!("EFBIG: file exceeds maximum read size ({MAX_READ_FILE_BYTES} bytes), read '{raw_path}'")
            }
        }));
    }

    let value = match encoding {
        Some("base64") => base64::engine::general_purpose::STANDARD.encode(&bytes),
        Some("utf8") | None => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) if strict_utf8 => {
                let _ = err;
                return Ok(json!({
                    "error": {
                        "code": "ERR_ENCODING_INVALID_ENCODED_DATA",
                        "message": format!("replaceFile: {raw_path} is not valid UTF-8"),
                        "path": raw_path,
                    }
                }));
            }
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        },
        Some(other) => return Err(format!("unsupported readFile encoding: {other}")),
    };
    Ok(json!({ "value": value }))
}

fn op_write_file(args: &Value, workdir: &Path) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let data = req_str(args, "data")?;
    let encoding = args.get("encoding").and_then(Value::as_str);
    let flag = args.get("flag").and_then(Value::as_str).unwrap_or("w");
    let mode = args
        .get("mode")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());

    let bytes = match encoding {
        Some("base64") => match base64::engine::general_purpose::STANDARD.decode(data) {
            Ok(decoded) => decoded,
            Err(err) => {
                return Ok(json!({
                    "error": {
                        "code": "EINVAL",
                        "syscall": "write",
                        "path": raw_path,
                        "message": format!("EINVAL: invalid base64 data: {err}")
                    }
                }));
            }
        },
        Some("utf8") | None => data.as_bytes().to_vec(),
        Some(other) => return Err(format!("unsupported writeFile encoding: {other}")),
    };

    let path = resolve_path(raw_path, workdir);
    let mut opts = OpenOptions::new();
    opts.write(true);
    match flag {
        "w" => {
            opts.create(true).truncate(true);
        }
        "wx" => {
            opts.create_new(true);
        }
        other => return Err(format!("unsupported writeFile flag: {other}")),
    }

    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(m);
    }

    let mut file = match opts.open(&path) {
        Ok(file) => file,
        Err(err) => return Ok(js_error("open", &err, Some(raw_path), None)),
    };

    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(err) = file.set_permissions(fs::Permissions::from_mode(m)) {
            return Ok(js_error("chmod", &err, Some(raw_path), None));
        }
    }

    if let Err(err) = file.write_all(&bytes) {
        return Ok(js_error("write", &err, Some(raw_path), None));
    }
    Ok(json!({ "value": null }))
}

fn op_rename(args: &Value, workdir: &Path) -> Result<Value, String> {
    let old_raw = req_str(args, "oldPath")?;
    let new_raw = req_str(args, "newPath")?;
    let old_path = resolve_path(old_raw, workdir);
    let new_path = resolve_path(new_raw, workdir);
    match fs::rename(&old_path, &new_path) {
        Ok(()) => Ok(json!({ "value": null })),
        Err(err) => Ok(js_error("rename", &err, Some(old_raw), Some(new_raw))),
    }
}

fn op_copy_file(args: &Value, workdir: &Path) -> Result<Value, String> {
    let src_raw = req_str(args, "src")?;
    let dest_raw = req_str(args, "dest")?;
    let src_path = resolve_path(src_raw, workdir);
    let dest_path = resolve_path(dest_raw, workdir);
    match copy_file_safe(&src_path, &dest_path) {
        Ok(()) => Ok(json!({ "value": null })),
        Err(err) => Ok(js_error("copyfile", &err, Some(src_raw), Some(dest_raw))),
    }
}

fn copy_file_safe(src: &Path, dest: &Path) -> io::Result<()> {
    let mut source = File::open(src)?;
    let src_meta = source.metadata()?;
    if src_meta.is_dir() {
        return Err(io::Error::from_raw_os_error(libc::EISDIR));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if let Ok(dest_meta) = fs::metadata(dest)
            && src_meta.dev() == dest_meta.dev()
            && src_meta.ino() == dest_meta.ino()
        {
            return Ok(());
        }
    }

    // Open without truncating first so we can verify (dev, ino) after open
    // and avoid wiping `source` if `dest` resolves to the same inode.
    let mut dst = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dest)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let dst_meta = dst.metadata()?;
        if src_meta.dev() == dst_meta.dev() && src_meta.ino() == dst_meta.ino() {
            return Ok(());
        }
    }
    dst.set_len(0)?;
    io::copy(&mut source, &mut dst)?;
    let _ = dst.set_permissions(src_meta.permissions());
    Ok(())
}

fn op_rm(args: &Value, workdir: &Path) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
    let path = resolve_path(raw_path, workdir);

    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound && force => {
            return Ok(json!({ "value": null }));
        }
        Err(err) => return Ok(js_error("lstat", &err, Some(raw_path), None)),
    };

    let result = if meta.is_dir() {
        if recursive {
            fs::remove_dir_all(&path)
        } else {
            return Ok(json!({
                "error": {
                    "code": "ERR_FS_EISDIR",
                    "syscall": "rm",
                    "path": raw_path,
                    "message": format!("Path is a directory: rm returned EISDIR (is a directory) {raw_path}")
                }
            }));
        }
    } else {
        fs::remove_file(&path)
    };

    match result {
        Ok(()) => Ok(json!({ "value": null })),
        Err(err) if err.kind() == io::ErrorKind::NotFound && force => Ok(json!({ "value": null })),
        Err(err) => Ok(js_error("rm", &err, Some(raw_path), None)),
    }
}

fn op_mkdir(args: &Value, workdir: &Path) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = args
        .get("mode")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let path = resolve_path(raw_path, workdir);

    let first_created = if recursive {
        first_missing_dir(&path)
    } else {
        None
    };

    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(m);
    }

    match builder.create(&path) {
        Ok(()) => {
            let value = first_created
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .unwrap_or(Value::Null);
            Ok(json!({ "value": value }))
        }
        Err(err) => Ok(js_error("mkdir", &err, Some(raw_path), None)),
    }
}

fn first_missing_dir(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut cur = Some(path);
    while let Some(p) = cur {
        if fs::symlink_metadata(p).is_ok() {
            break;
        }
        missing.push(p.to_path_buf());
        cur = p.parent().filter(|parent| !parent.as_os_str().is_empty());
    }
    missing.pop()
}

fn op_chmod(args: &Value, workdir: &Path) -> Result<Value, String> {
    let raw_path = req_str(args, "path")?;
    let mode = args
        .get("mode")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| "chmod requires integer mode".to_string())?;
    let path = resolve_path(raw_path, workdir);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        match fs::set_permissions(&path, fs::Permissions::from_mode(mode)) {
            Ok(()) => Ok(json!({ "value": null })),
            Err(err) => Ok(js_error("chmod", &err, Some(raw_path), None)),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(json!({ "value": null }))
    }
}

fn req_str<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    args.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("fs call missing string field '{field}'"))
}

fn map_os_error(err: &io::Error) -> &'static str {
    #[cfg(unix)]
    if let Some(raw) = err.raw_os_error() {
        match raw {
            libc::ENOENT => return "ENOENT",
            libc::EACCES => return "EACCES",
            libc::EPERM => return "EPERM",
            libc::EEXIST => return "EEXIST",
            libc::EISDIR => return "EISDIR",
            libc::ENOTDIR => return "ENOTDIR",
            libc::ENOTEMPTY => return "ENOTEMPTY",
            libc::EBUSY => return "EBUSY",
            libc::ENOSPC => return "ENOSPC",
            libc::EROFS => return "EROFS",
            libc::ENAMETOOLONG => return "ENAMETOOLONG",
            libc::ELOOP => return "ELOOP",
            libc::EINVAL => return "EINVAL",
            libc::EXDEV => return "EXDEV",
            _ => {}
        }
    }
    match err.kind() {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::IsADirectory => "EISDIR",
        io::ErrorKind::NotADirectory => "ENOTDIR",
        io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        io::ErrorKind::InvalidInput => "EINVAL",
        _ => "EIO",
    }
}

fn js_error(syscall: &str, err: &io::Error, path: Option<&str>, dest: Option<&str>) -> Value {
    let code = map_os_error(err);
    let mut obj = serde_json::Map::new();
    obj.insert("code".into(), Value::String(code.into()));
    obj.insert("syscall".into(), Value::String(syscall.into()));
    if let Some(errno) = err.raw_os_error() {
        obj.insert("errno".into(), json!(-errno));
    }
    if let Some(p) = path {
        obj.insert("path".into(), Value::String(p.into()));
    }
    if let Some(d) = dest {
        obj.insert("dest".into(), Value::String(d.into()));
    }
    let message = match (path, dest) {
        (Some(p), Some(d)) => format!("{code}: {err}, {syscall} '{p}' -> '{d}'"),
        (Some(p), None) => format!("{code}: {err}, {syscall} '{p}'"),
        _ => format!("{code}: {err}, {syscall}"),
    };
    obj.insert("message".into(), Value::String(message));
    json!({ "error": Value::Object(obj) })
}
