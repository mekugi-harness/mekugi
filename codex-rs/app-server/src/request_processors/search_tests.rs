use super::*;
use tempfile::TempDir;
use tokio::sync::mpsc;

#[tokio::test]
async fn connection_closed_drops_only_disconnected_fuzzy_search_sessions() {
    let (outgoing_tx, _outgoing_rx) = mpsc::channel(16);
    let outgoing = Arc::new(OutgoingMessageSender::new(
        outgoing_tx,
        codex_analytics::AnalyticsEventsClient::disabled(),
    ));
    let processor = SearchRequestProcessor::new(outgoing);
    let root = TempDir::new().expect("temp dir");
    let roots = vec![root.path().to_string_lossy().into_owned()];

    let conn_a = ConnectionId(1);
    let conn_b = ConnectionId(2);

    processor
        .fuzzy_file_search_session_start_response(
            conn_a,
            FuzzyFileSearchSessionStartParams {
                session_id: "sess-a".to_string(),
                roots: roots.clone(),
            },
        )
        .await
        .expect("start sess-a");
    processor
        .fuzzy_file_search_session_start_response(
            conn_b,
            FuzzyFileSearchSessionStartParams {
                session_id: "sess-b".to_string(),
                roots,
            },
        )
        .await
        .expect("start sess-b");

    processor.connection_closed(conn_a).await;

    let err = processor
        .fuzzy_file_search_session_update_response(FuzzyFileSearchSessionUpdateParams {
            session_id: "sess-a".to_string(),
            query: "foo".to_string(),
        })
        .await
        .expect_err("sess-a should be dropped on disconnect");
    assert!(err.message.contains("sess-a"));

    processor
        .fuzzy_file_search_session_update_response(FuzzyFileSearchSessionUpdateParams {
            session_id: "sess-b".to_string(),
            query: "foo".to_string(),
        })
        .await
        .expect("sess-b should remain active");

    processor.connection_closed(conn_b).await;
}
