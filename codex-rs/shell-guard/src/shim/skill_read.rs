use crate::protocol::SKILL_READ_RECEIPT_ENV_VAR;
use crate::shim::ShimContext;
use crate::shim::paths::guard_paths;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::process::Command;

pub(super) fn path_without_shim(ctx: &ShimContext, path: &OsStr) -> Option<OsString> {
    let dir = ctx.skill_read_receipt.as_deref()?.parent()?;
    std::env::join_paths(std::env::split_paths(path).filter(|entry| entry != dir)).ok()
}

/// Forward the original command and report only its own successful exit.
pub(super) fn run_skill_read(
    ctx: &ShimContext,
    target: &str,
    argv0: &str,
    default_path: bool,
    args: &[OsString],
) -> i32 {
    let explicit = target.contains('/').then_some(target);
    let (_, real) = match guard_paths("skills-mgr", explicit, default_path) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("{target}: {err}");
            return 127;
        }
    };
    let mut command = Command::new(&real);
    command.arg0(argv0).args(args);
    if let Some(path) = std::env::var_os("PATH")
        && let Some(path) = path_without_shim(ctx, &path)
    {
        command.env("PATH", path);
    }
    command.env_remove(SKILL_READ_RECEIPT_ENV_VAR);
    let (Some(name), Some(path)) = (skill_name(args), ctx.skill_read_receipt.as_deref()) else {
        let err = command.exec();
        eprintln!("{target}: {err}");
        return 126;
    };
    let status = match command.status() {
        Ok(status) => status,
        Err(err) => {
            eprintln!("{target}: {err}");
            return 126;
        }
    };
    if status.success()
        && let Ok(mut receipt) = OpenOptions::new()
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        && receipt
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() < 64 * 1024)
    {
        // Append one record at a time, including when pipeline steps overlap.
        let _ = receipt.write_all(format!("{name}\n").as_bytes());
    }
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or_default())
}

fn skill_name(args: &[OsString]) -> Option<&str> {
    let [command, rest @ ..] = args else {
        return None;
    };
    if command != "get" {
        return None;
    }
    let target = rest
        .iter()
        .find(|arg| !matches!(arg.to_str(), Some("--claude" | "--grok" | "--codex")))?
        .to_str()?;
    let name = target.split('/').next()?;
    (!name.is_empty()
        && name.len() <= 256
        && !name.starts_with('-')
        && !name.contains(char::is_control))
    .then_some(name)
}
