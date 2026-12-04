//! Git global option and subcommand scanner.

/// Git global options that consume the following argv token as a value.
const GIT_GLOBAL_VALUE_OPTS: &[&[u8]] = &[
    b"-C",
    b"-c",
    b"--git-dir",
    b"--work-tree",
    b"--namespace",
    b"--config-env",
    b"--super-prefix",
    b"--attr-source",
];

fn is_git_global_value_opt(arg: impl AsRef<[u8]>) -> bool {
    let bytes = arg.as_ref();
    GIT_GLOBAL_VALUE_OPTS.contains(&bytes)
}

/// Result of scanning Git global options in an argument slice (after `git`).
#[derive(Debug, PartialEq, Eq)]
pub struct GitInvocation<'a, T> {
    pub globals: Vec<&'a T>,
    pub command: &'a T,
    pub rest: &'a [T],
}

/// Scan `args` (the tokens *after* `git`) past global options up to the first
/// positional subcommand, returning `None` if an option in `abort_flags` is
/// encountered, a value option is missing its operand, or no subcommand exists.
pub fn scan_git_invocation<'a, T: AsRef<[u8]>>(
    args: &'a [T],
    abort_flags: &[&[u8]],
) -> Option<GitInvocation<'a, T>> {
    let mut globals = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let bytes = arg.as_ref();
        if is_git_global_value_opt(bytes) {
            let value = args.get(i + 1)?;
            globals.push(arg);
            globals.push(value);
            i += 2;
            continue;
        }
        if !bytes.starts_with(b"-") || bytes == b"-" {
            return Some(GitInvocation {
                globals,
                command: arg,
                rest: &args[i + 1..],
            });
        }
        if abort_flags.contains(&bytes) {
            return None;
        }
        globals.push(arg);
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn scans_all_global_value_opts_including_config_env_and_super_prefix() {
        let args = [
            "-C",
            "/repo",
            "--config-env",
            "user.name=NAME",
            "--super-prefix",
            "sub/",
            "--attr-source",
            "HEAD",
            "--no-pager",
            "worktree",
            "add",
            "../wt",
        ];
        let inv = scan_git_invocation(&args, &[b"--help"]).expect("subcommand");
        assert_eq!(*inv.command, "worktree");
        assert_eq!(inv.rest, &["add", "../wt"]);
    }

    #[test]
    fn aborts_on_abort_flags_and_missing_value_operand() {
        assert_eq!(scan_git_invocation(&["--help", "push"], &[b"--help"]), None);
        assert_eq!(scan_git_invocation(&["--config-env"], &[]), None);
    }
}
