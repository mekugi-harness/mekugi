use super::*;
use crate::receipts::ReceiptRecorder;
use codex_app_server_protocol::CommandAction;
use codex_app_server_protocol::ThreadItemPayload;
use std::path::Path;

#[tokio::test]
async fn route_two_cells_to_their_turn_without_reusing_command_ids() -> io::Result<()> {
    let inbox = ReceiptInbox::bind().await?;
    let ticket = inbox.ticket();
    let code = format!(
        r#"// @exec: {{"receipt":"{ticket}","yield_time_ms":42}}
text("ok")"#
    );
    assert!(crate::parse_exec_source(&code).is_err());
    let (parsed, route) = crate::parse_devbox_exec_source(&code).unwrap();
    assert_eq!(parsed.code, r#"text("ok")"#);
    assert_eq!(parsed.yield_time_ms, Some(42));
    let route = Uuid::parse_str(&route.unwrap()).unwrap();
    let receipt = || {
        let rec = ReceiptRecorder::new();
        rec.record_run("rg needle src/".into(), None, Some(1), None);
        TurnReceipt {
            started_at_ms: 1,
            completed_at_ms: 2,
            items: rec.build_turn_items(Path::new("/tmp"), None),
        }
    };
    let mut ids = std::collections::HashSet::new();
    for _ in 0..2 {
        let read = async {
            let (receipt, mut ack) = inbox.receive().await?;
            ack.write_u8(1).await?;
            Ok::<_, io::Error>(receipt)
        };
        let ((), received) = tokio::try_join!(receipt().deliver(route), read)?;
        let item = received.items.into_iter().next().unwrap();
        assert!(ids.insert(item.id()));
        let ThreadItemPayload::CommandExecution {
            command_actions, ..
        } = item.into()
        else {
            panic!("expected a native command");
        };
        assert!(
            matches!(&command_actions[..], [CommandAction::Search { query: Some(q), .. }] if q == "needle")
        );
    }
    drop(inbox);
    assert!(receipt().deliver(route).await.is_err());
    Ok(())
}
