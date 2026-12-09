use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;

use anyhow::Result;

use crate::ChildFds;
use crate::SpawnedProcess;
use crate::TerminalSize;
use crate::terminal_queries::respond_to_terminal_queries;

/// Terminal and standard I/O options for a prepared command.
pub struct SpawnOptions<'a> {
    pub tty: bool,
    pub stdin_open: bool,
    pub inherited_fds: ChildFds<'a>,
}

/// Process launch request shared by local and exec-server execution.
pub struct SpawnRequest<'a> {
    pub program: &'a OsStr,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a HashMap<String, String>,
    pub arg0: &'a Option<String>,
    pub tty: bool,
    pub stdin_open: bool,
    pub inherited_fds: ChildFds<'a>,
}

/// Spawn a process using PTY or pipes according to the request options.
pub async fn spawn_process(request: SpawnRequest<'_>) -> Result<SpawnedProcess> {
    let tty = request.tty;
    let finish_spawn = |spawned| {
        if tty {
            respond_to_terminal_queries(spawned)
        } else {
            spawned
        }
    };

    let spawned = if tty {
        crate::pty::spawn_process(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            TerminalSize::default(),
            request.inherited_fds,
        )
        .await
    } else if request.stdin_open {
        crate::pipe::spawn_process(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            request.inherited_fds.as_slice(),
        )
        .await
    } else {
        crate::pipe::spawn_process_no_stdin(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            request.inherited_fds.as_slice(),
        )
        .await
    };
    spawned.map(finish_spawn)
}
