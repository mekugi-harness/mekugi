//! Shared Git global-flag and worktree-subcommand argv scanner.

/// Git global options that consume the following argv token as a value.
pub const GIT_GLOBAL_VALUE_OPTS: &[&[u8]] = &[
    b"-C",
    b"-c",
    b"--git-dir",
    b"--work-tree",
    b"--namespace",
    b"--config-env",
    b"--super-prefix",
    b"--attr-source",
];

/// `git worktree <op>` subcommands that mutate worktree state.
pub const GIT_WORKTREE_MUTATING_OPS: &[&[u8]] = &[
    b"add",
    b"remove",
    b"move",
    b"repair",
    b"prune",
    b"lock",
    b"unlock",
];

pub fn is_git_global_value_opt(arg: impl AsRef<[u8]>) -> bool {
    let bytes = arg.as_ref();
    GIT_GLOBAL_VALUE_OPTS.contains(&bytes)
}

pub fn is_git_worktree_mutating_op(op: impl AsRef<[u8]>) -> bool {
    let bytes = op.as_ref();
    GIT_WORKTREE_MUTATING_OPS.contains(&bytes)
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

/// Iterator-based scanner over `args` (the tokens *after* `git`), advancing the
/// iterator past global flags and returning the first positional subcommand
/// (leaving the remaining arguments in `args`).
pub fn next_git_subcommand<T: AsRef<[u8]>>(args: &mut impl Iterator<Item = T>) -> Option<T> {
    while let Some(arg) = args.next() {
        let bytes = arg.as_ref();
        if is_git_global_value_opt(bytes) {
            args.next()?;
            continue;
        }
        if bytes.starts_with(b"-") && bytes != b"-" {
            continue;
        }
        return Some(arg);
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
        assert!(is_git_worktree_mutating_op(inv.rest[0]));

        let mut iter = args.iter().map(|s| s.as_bytes());
        assert_eq!(next_git_subcommand(&mut iter), Some(b"worktree".as_slice()));
        assert!(iter.next().is_some_and(is_git_worktree_mutating_op));
    }

    #[test]
    fn aborts_on_abort_flags_and_missing_value_operand() {
        assert_eq!(scan_git_invocation(&["--help", "push"], &[b"--help"]), None);
        assert_eq!(scan_git_invocation(&["--config-env"], &[]), None);
        let mut iter = [b"--super-prefix".as_slice()].into_iter();
        assert_eq!(next_git_subcommand(&mut iter), None);
    }
}
