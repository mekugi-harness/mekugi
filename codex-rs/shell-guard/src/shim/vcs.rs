use crate::classifier::remote;
use crate::classifier::remote::gh;
use crate::protocol::GuardKind;
use crate::protocol::ShimRequest;
use crate::protocol::VCS_TOOLS;
use crate::shim::ShimContext;
use crate::shim::client::send_request;
use crate::shim::paths::guard_environment;
use crate::shim::paths::guard_paths;
use std::ffi::OsString;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

pub(crate) fn run_vcs(
    ctx: &ShimContext,
    target: &str,
    argv0: &str,
    default_path: bool,
    args: &[OsString],
) -> i32 {
    let name = Path::new(target)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(target);
    if !VCS_TOOLS.contains(&name) {
        return 1;
    }
    let explicit = target.contains('/').then_some(target);
    let (_guard_dir, real) = match guard_paths(name, explicit, default_path) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("{name}: {err}");
            return 127;
        }
    };

    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push(name.to_owned());
    argv.extend(args.iter().map(|arg| arg.to_string_lossy().into_owned()));

    let environment = guard_environment(&real);
    let lookup = |globals: &[String], alias: &str| -> Option<String> {
        // An alias query must use the same path bytes as the command.
        if args.iter().any(|arg| arg.to_str().is_none()) {
            return None;
        }
        let mut cmd = Command::new(&real);
        cmd.args(globals)
            .args(["config", "--get", &format!("alias.{alias}")])
            .env_clear()
            .envs(environment.iter().map(|(k, v)| (k, v)));
        let output = cmd.output().ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Some(text.strip_suffix('\n').unwrap_or(&text).to_owned())
    };

    let mut snapshot = None;
    let guarded = if name == "gh" {
        match gh::classify(&argv[1..]) {
            gh::Action::Read => false,
            gh::Action::Guarded => true,
            gh::Action::File(query) => {
                if args.iter().all(|arg| arg.to_str().is_some()) {
                    snapshot = snapshot_query(query, args);
                }
                snapshot.is_none()
            }
        }
    } else {
        remote::writes(&argv, Some(&lookup))
    };
    if guarded {
        if args.iter().any(|arg| arg.to_str().is_none()) {
            eprintln!("mekugi: cannot request exact approval for non-UTF-8 arguments");
            return 1;
        }
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let req = ShimRequest {
            kind: GuardKind::RemoteWrite,
            thread_id: ctx.thread_id.clone(),
            item_id: ctx.item_id.clone(),
            cwd,
            argv,
            executable: real.to_string_lossy().into_owned(),
        };
        match send_request(ctx.socket_path.as_deref(), &req) {
            Ok(reply) if reply.ok => {}
            Ok(reply) => {
                let reason = reply.reason.as_deref().unwrap_or("denied");
                eprintln!("mekugi: remote write denied: {reason}");
                return 1;
            }
            Err(reason) => {
                eprintln!("mekugi: remote write denied: {reason}");
                return 1;
            }
        }
    }

    let mut cmd = Command::new(&real);
    cmd.arg0(argv0).env_clear().envs(environment);
    if let Some((args, body)) = snapshot {
        cmd.args(args).stdin(body);
    } else {
        cmd.args(args);
    }
    let err = cmd.exec();
    eprintln!("{name}: {err}");
    126
}

fn snapshot_query(query: gh::FileQuery<'_>, args: &[OsString]) -> Option<(Vec<OsString>, File)> {
    // Inspect the open file, not a prior path stat. A replacement FIFO must
    // not block the shim before it can ask for approval.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(query.path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > gh::MAX_QUERY_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(gh::MAX_QUERY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > gh::MAX_QUERY_BYTES || !query.kind.is_read_only(&bytes) {
        return None;
    }

    // gh must consume the validated bytes, not reopen the original pathname.
    // Use its stdin forms without putting the query in the child argv.
    let mut body = tempfile::tempfile().ok()?;
    body.write_all(&bytes).ok()?;
    body.rewind().ok()?;
    let mut args = args.to_vec();
    let flag = match query.kind {
        gh::FileKind::Field => "--field=query=@-",
        gh::FileKind::Input => "--input=-",
    };
    args.splice(query.option, [OsString::from(flag)]);
    if matches!(query.kind, gh::FileKind::Input) {
        // Match gh's regular-file Content-Length default; user headers still win.
        args.insert(
            0,
            format!("--header=Content-Length: {}", bytes.len()).into(),
        );
    }
    Some((args, body))
}

#[cfg(test)]
#[path = "vcs_tests.rs"]
mod tests;
