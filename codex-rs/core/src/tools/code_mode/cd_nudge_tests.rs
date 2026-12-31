use super::CdNudgeTracker;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

const W1: &str = "thread:0";
const W2: &str = "thread:1";

#[test]
fn git_worktree_add_nudges_once_per_context_with_relative_path() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/feat");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(
        c1,
        None,
        "git worktree add .worktrees/feat -b feat main",
        root.path(),
        true,
    );
    assert_eq!(
        tracker.finish_cell(c1, false, Some(root.path()), W1),
        Some(
            r#"Hint: call cd(".worktrees/feat") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );

    // One-shot per directory within the same context window.
    let c2 = "c2";
    tracker.record_exec_command(
        c2,
        None,
        "git worktree add .worktrees/feat -b feat main",
        root.path(),
        true,
    );
    assert_eq!(tracker.finish_cell(c2, false, Some(root.path()), W1), None);

    // Rotating to a new context window resets the one-shot set.
    let c3 = "c3";
    tracker.record_exec_command(
        c3,
        None,
        "git worktree add .worktrees/feat -b feat main",
        root.path(),
        true,
    );
    assert_eq!(
        tracker.finish_cell(c3, false, Some(root.path()), W2),
        Some(
            r#"Hint: call cd(".worktrees/feat") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );
}

#[test]
fn git_worktree_add_suppressed_when_cd_requested_or_failed() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/feat");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(
        c1,
        None,
        "git worktree add .worktrees/feat -b feat",
        root.path(),
        false,
    );
    assert_eq!(tracker.finish_cell(c1, false, Some(root.path()), W1), None);

    let c2 = "c2";
    tracker.record_exec_command(
        c2,
        None,
        "git worktree add -b feat .worktrees/feat",
        root.path(),
        true,
    );
    assert_eq!(tracker.finish_cell(c2, true, Some(root.path()), W1), None);
}

#[test]
fn git_worktree_add_parses_quoted_spaces_chains_and_dash_c() {
    let root = TempDir::new().unwrap();
    let sub = root.path().join("repo");
    let wt = sub.join(".worktrees/my fix");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(
        c1,
        None,
        r#"echo ok && GIT_CONFIG_GLOBAL=/dev/null git -C repo worktree add --detach '.worktrees/my fix' HEAD"#,
        root.path(),
        true,
    );
    assert_eq!(
        tracker.finish_cell(c1, false, Some(root.path()), W1),
        Some(
            r#"Hint: call cd("repo/.worktrees/my fix") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );
}

#[test]
fn git_worktree_add_ignores_shell_variables() {
    let root = TempDir::new().unwrap();
    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(
        c1,
        None,
        r#"git worktree add "$WT" -b feat"#,
        root.path(),
        true,
    );
    assert_eq!(tracker.finish_cell(c1, false, Some(root.path()), W1), None);
}

#[test]
fn repeated_explicit_workdir_nudges_once_per_context() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/fix");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(c1, Some(wt.clone()), "git status", &wt, true);
    assert_eq!(tracker.finish_cell(c1, false, Some(root.path()), W1), None);

    // Pure JS/fs cell between two workdir cells preserves the streak.
    let c2 = "c2";
    assert_eq!(tracker.finish_cell(c2, false, Some(root.path()), W1), None);

    let c3 = "c3";
    tracker.record_exec_command(c3, Some(wt.clone()), "cargo test", &wt, false);
    assert_eq!(
        tracker.finish_cell(c3, false, Some(root.path()), W1),
        Some(
            r#"Hint: call cd(".worktrees/fix") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );

    // Subsequent cells in the same dir and context window do not repeat.
    let c4 = "c4";
    tracker.record_exec_command(c4, Some(wt.clone()), "git diff", &wt, true);
    assert_eq!(tracker.finish_cell(c4, false, Some(root.path()), W1), None);
    let c5 = "c5";
    tracker.record_exec_command(c5, Some(wt.clone()), "git status", &wt, true);
    assert_eq!(tracker.finish_cell(c5, false, Some(root.path()), W1), None);

    // New context window resets both streak and nudged set.
    let c6 = "c6";
    tracker.record_exec_command(c6, Some(wt.clone()), "git status", &wt, true);
    assert_eq!(tracker.finish_cell(c6, false, Some(root.path()), W2), None);
    let c7 = "c7";
    tracker.record_exec_command(c7, Some(wt.clone()), "git diff", &wt, true);
    assert_eq!(
        tracker.finish_cell(c7, false, Some(root.path()), W2),
        Some(
            r#"Hint: call cd(".worktrees/fix") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );
}

#[test]
fn default_cwd_command_breaks_workdir_streak() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/fix");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(c1, Some(wt.clone()), "git status", &wt, true);
    assert_eq!(tracker.finish_cell(c1, false, Some(root.path()), W1), None);

    let c2 = "c2";
    tracker.record_exec_command(c2, None, "git status", root.path(), true);
    assert_eq!(tracker.finish_cell(c2, false, Some(root.path()), W1), None);

    let c3 = "c3";
    tracker.record_exec_command(c3, Some(wt.clone()), "git status", &wt, true);
    assert_eq!(tracker.finish_cell(c3, false, Some(root.path()), W1), None);
}
