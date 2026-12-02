/// Only worktree operations confer diagnostic provenance on their descendants.
pub(super) fn is_vcs_diagnostic_git_argv<'a>(
    mut args: impl Iterator<Item = &'a [u8]>,
    ancestor: bool,
) -> bool {
    let _ = args.next();
    let Some(sub) = codex_shell_command::git_argv::next_git_subcommand(&mut args) else {
        return false;
    };
    if sub == b"worktree" {
        return args
            .next()
            .is_some_and(codex_shell_command::git_argv::is_git_worktree_mutating_op);
    }
    !ancestor
        && matches!(
            sub,
            b"checkout"
                | b"switch"
                | b"restore"
                | b"reset"
                | b"merge"
                | b"rebase"
                | b"pull"
                | b"stash"
                | b"cherry-pick"
                | b"revert"
                | b"clean"
        )
}
