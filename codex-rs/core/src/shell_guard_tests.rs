use super::*;
use crate::away_mode::AwayMode;

#[tokio::test(start_paused = true)]
async fn decision_deadline_pauses_while_away_and_resumes_with_remaining_time() {
    let away = AwayMode::default();
    let elicitations = ElicitationService::new();
    let paused = elicitations.subscribe();
    let deadline = wait_for_decision_timeout(
        away.subscribe(),
        elicitations,
        /*pause*/ None,
        Duration::from_secs(300),
    );
    tokio::pin!(deadline);
    assert!(futures::poll!(&mut deadline).is_pending());
    tokio::time::advance(Duration::from_secs(200)).await;

    away.toggle();
    assert!(futures::poll!(&mut deadline).is_pending());
    assert!(*paused.borrow());
    tokio::time::advance(Duration::from_secs(600)).await;
    assert!(futures::poll!(&mut deadline).is_pending());

    away.clear();
    assert!(futures::poll!(&mut deadline).is_pending());
    assert!(!*paused.borrow());
    tokio::time::advance(Duration::from_secs(99)).await;
    assert!(futures::poll!(&mut deadline).is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    deadline.await;
}

fn make_shim_request(kind: GuardKind, executable: &str, argv: &[&str]) -> ShimRequest {
    ShimRequest {
        kind,
        cwd: "/tmp".to_owned(),
        executable: executable.to_owned(),
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        thread_id: "thread-1".to_owned(),
        item_id: "item-1".to_owned(),
    }
}

#[test]
fn session_approval_key_groups_repeated_gh_pr_close_and_separates_other_actions() {
    let close_239 = make_shim_request(
        GuardKind::RemoteWrite,
        "/usr/bin/gh",
        &["gh", "pr", "close", "239"],
    );
    let close_237 = make_shim_request(
        GuardKind::RemoteWrite,
        "gh",
        &["gh", "-R", "mekugi-harness/mekugi", "pr", "close", "237"],
    );
    let pr_merge = make_shim_request(GuardKind::RemoteWrite, "gh", &["gh", "pr", "merge", "239"]);
    assert_eq!(
        session_approval_key(&close_239),
        session_approval_key(&close_237)
    );
    assert_ne!(
        session_approval_key(&close_239),
        session_approval_key(&pr_merge)
    );
}

#[test]
fn session_approval_key_extracts_git_subcommand_and_skips_secrets() {
    let push_a = make_shim_request(
        GuardKind::RemoteWrite,
        "/usr/bin/git",
        &["git", "-C", "/repo", "push", "origin", "feat-a"],
    );
    let push_b = make_shim_request(
        GuardKind::RemoteWrite,
        "git",
        &["git", "push", "origin", "feat-b"],
    );
    let secret = make_shim_request(
        GuardKind::SudoPassword,
        "sudo",
        &["sudo", "apt-get", "update"],
    );
    assert_eq!(session_approval_key(&push_a), session_approval_key(&push_b));
    assert_eq!(session_approval_key(&secret), None);
    let sudo = make_shim_request(GuardKind::Sudo, "sudo", &["sudo", "apt-get", "update"]);
    assert_eq!(session_approval_key(&sudo), None);
}
