use super::CdNudgeTracker;
use super::parse_git_worktree_add_target;
use pretty_assertions::assert_eq;
use std::path::Path;
use tempfile::TempDir;

const W1: &str = "thread:0";
const W2: &str = "thread:1";

fn finish_with_fs(
    tracker: &mut CdNudgeTracker,
    cell_id: &str,
    requested_cd: bool,
    current_cwd: Option<&Path>,
    window_id: &str,
) -> Option<String> {
    let candidate = tracker.take_candidate(cell_id, requested_cd, current_cwd, window_id)?;
    let is_dir = candidate.dir.is_dir();
    tracker.commit_candidate(candidate, is_dir, window_id)
}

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
        parse_git_worktree_add_target("git worktree add .worktrees/feat -b feat main", root.path()),
    );
    assert_eq!(
        finish_with_fs(&mut tracker, c1, false, Some(root.path()), W1),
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
        parse_git_worktree_add_target("git worktree add .worktrees/feat -b feat main", root.path()),
    );
    assert_eq!(
        finish_with_fs(&mut tracker, c2, false, Some(root.path()), W1),
        None
    );

    // Rotating to a new context window resets the one-shot set.
    let c3 = "c3";
    tracker.record_exec_command(
        c3,
        None,
        parse_git_worktree_add_target("git worktree add .worktrees/feat -b feat main", root.path()),
    );
    assert_eq!(
        finish_with_fs(&mut tracker, c3, false, Some(root.path()), W2),
        Some(
            r#"Hint: call cd(".worktrees/feat") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );
}

#[test]
fn git_worktree_add_suppressed_when_cd_requested_or_denied_by_sandbox() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/feat");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(
        c1,
        None,
        parse_git_worktree_add_target("git worktree add .worktrees/feat -b feat", root.path()),
    );
    // Sandbox denies reading the candidate directory -> suppressed and not marked nudged.
    let cand = tracker
        .take_candidate(c1, false, Some(root.path()), W1)
        .unwrap();
    assert_eq!(tracker.commit_candidate(cand, false, W1), None);

    let c2 = "c2";
    tracker.record_exec_command(
        c2,
        None,
        parse_git_worktree_add_target("git worktree add -b feat .worktrees/feat", root.path()),
    );
    assert_eq!(
        finish_with_fs(&mut tracker, c2, true, Some(root.path()), W1),
        None
    );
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
        parse_git_worktree_add_target(
            r#"echo ok && GIT_CONFIG_GLOBAL=/dev/null git -C repo worktree add --detach '.worktrees/my fix' HEAD"#,
            root.path(),
        ),
    );
    assert_eq!(
        finish_with_fs(&mut tracker, c1, false, Some(root.path()), W1),
        Some(
            r#"Hint: call cd("repo/.worktrees/my fix") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );
}

#[test]
fn git_worktree_add_ignores_shell_variables_and_or_fallback_branches() {
    let root = Path::new("/repo");
    assert_eq!(
        parse_git_worktree_add_target(r#"git worktree add "$WT" -b feat"#, root),
        None
    );
    assert_eq!(
        parse_git_worktree_add_target(
            "true || git worktree add .worktrees/skipped -b skipped",
            root
        ),
        None
    );
}

#[test]
fn repeated_explicit_workdir_nudges_once_per_context() {
    let root = TempDir::new().unwrap();
    let wt = root.path().join(".worktrees/fix");
    std::fs::create_dir_all(&wt).unwrap();

    let mut tracker = CdNudgeTracker::default();
    let c1 = "c1";
    tracker.record_exec_command(c1, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c1, false, Some(root.path()), W1),
        None
    );

    // Pure JS/fs cell between two workdir cells preserves the streak.
    let c2 = "c2";
    assert_eq!(
        finish_with_fs(&mut tracker, c2, false, Some(root.path()), W1),
        None
    );

    let c3 = "c3";
    tracker.record_exec_command(c3, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c3, false, Some(root.path()), W1),
        Some(
            r#"Hint: call cd(".worktrees/fix") to switch thread cwd for multi-step work."#
                .to_string()
        )
    );

    // Subsequent cells in the same dir and context window do not repeat.
    let c4 = "c4";
    tracker.record_exec_command(c4, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c4, false, Some(root.path()), W1),
        None
    );
    let c5 = "c5";
    tracker.record_exec_command(c5, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c5, false, Some(root.path()), W1),
        None
    );

    // New context window resets both streak and nudged set.
    let c6 = "c6";
    tracker.record_exec_command(c6, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c6, false, Some(root.path()), W2),
        None
    );
    let c7 = "c7";
    tracker.record_exec_command(c7, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c7, false, Some(root.path()), W2),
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
    tracker.record_exec_command(c1, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c1, false, Some(root.path()), W1),
        None
    );

    let c2 = "c2";
    tracker.record_exec_command(c2, None, None);
    assert_eq!(
        finish_with_fs(&mut tracker, c2, false, Some(root.path()), W1),
        None
    );

    let c3 = "c3";
    tracker.record_exec_command(c3, Some(wt.clone()), None);
    assert_eq!(
        finish_with_fs(&mut tracker, c3, false, Some(root.path()), W1),
        None
    );
}
