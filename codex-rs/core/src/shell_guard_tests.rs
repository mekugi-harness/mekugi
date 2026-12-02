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
