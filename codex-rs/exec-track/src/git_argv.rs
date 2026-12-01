/// Only worktree operations confer diagnostic provenance on their descendants.
pub(super) fn is_vcs_diagnostic_git_argv<'a>(
    mut args: impl Iterator<Item = &'a [u8]>,
    ancestor: bool,
) -> bool {
    let _ = args.next();
    let mut skip_next = false;
    while let Some(arg) = args.next() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            arg,
            b"-C" | b"-c" | b"--git-dir" | b"--work-tree" | b"--namespace" | b"--config-env"
        ) {
            skip_next = true;
            continue;
        }
        if arg.starts_with(b"-") {
            continue;
        }
        if arg == b"worktree" {
            return args.next().is_some_and(|op| {
                matches!(
                    op,
                    b"add" | b"remove" | b"move" | b"repair" | b"prune" | b"lock" | b"unlock"
                )
            });
        }
        return !ancestor
            && matches!(
                arg,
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
            );
    }
    false
}
