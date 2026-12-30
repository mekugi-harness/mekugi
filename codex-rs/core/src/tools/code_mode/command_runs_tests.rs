use super::*;
use serde_json::json;

#[tokio::test]
async fn terminal_drain_keeps_an_outstanding_launch_and_late_results_do_not_reopen_it() {
    let (session, _) = crate::session::tests::make_session_and_context().await;
    let service = &session.services.code_mode_service;
    let cell = CellId::new("cell".into());
    let key = format!("exec-{}", Uuid::new_v4());
    let name = ToolName::plain("exec_command").with_default_namespace();
    let call = service.shell_call(&cell, &name, &key, Some(2)).unwrap();
    service.finish_cell_dispatch(&cell);
    let runs = service.take_run_receipts(&cell);
    assert_eq!(runs[&1].header, "[r1:2] dispatched");
    assert!(runs[&1].destination.is_none());
    service.clear_cell_fs(&cell).await;
    service.observe_shell(&cell, call, None);
    assert!(!service.lock_cell_receipts().contains_key(&cell));
}

#[test]
fn permanent_event_id_does_not_allow_preview_before_or_after_a_blocked_review() {
    let mut index = RunIndex::default();
    let id = Uuid::new_v4();
    let key = format!("exec-{id}");
    index.by_event.insert(
        id,
        Run {
            number: 1,
            slot: Some(1),
        },
    );
    assert!(!index.can_preview(&key));
    let blocked = json!({"session_id": 42, "status": "completed", "result_blocked": true});
    index.observe(id, &blocked).expect("known command");
    assert!(!index.can_preview(&key));

    let mut restored = RunIndex::default();
    restored.restore_runs(&index.snapshot());
    assert!(!restored.can_preview(&key));
}
