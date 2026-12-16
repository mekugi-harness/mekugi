use super::*;
use tempfile::TempDir;
use tokio::sync::mpsc;

#[tokio::test]
async fn connection_closed_drops_only_disconnected_fuzzy_search_sessions() {
    let (outgoing_tx, _outgoing_rx) = mpsc::channel(16);
    let outgoing = Arc::new(OutgoingMessageSender::new(outgoing_tx));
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

#[tokio::test]
async fn disconnected_one_shot_search_does_not_cancel_another_connection() -> anyhow::Result<()> {
    let (tx, _rx) = mpsc::channel(1);
    let processor = SearchRequestProcessor::new(Arc::new(OutgoingMessageSender::new(tx)));
    let root = TempDir::new()?;
    std::fs::write(root.path().join("readme.md"), "")?;
    let disconnect = CancellationToken::new();
    disconnect.cancel();
    let peer_key = (ConnectionId(2), "token".to_string());
    let peer_flag = Arc::new(AtomicBool::new(false));
    processor
        .pending_fuzzy_searches
        .lock()
        .await
        .insert(peer_key.clone(), peer_flag.clone());
    for cancellation_token in [None, Some("token".to_string())] {
        let params = FuzzyFileSearchParams {
            query: "readme".to_string(),
            roots: vec![root.path().to_string_lossy().into_owned()],
            cancellation_token,
        };
        let result = processor
            .fuzzy_file_search(
                ConnectionId(1),
                &disconnect,
                params,
                FuzzyFileSearchMode::ExplicitRoots,
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        assert!(result.files.is_empty());
    }
    assert!(!peer_flag.load(Ordering::Relaxed));
    let pending = processor.pending_fuzzy_searches.lock().await;
    assert_eq!(pending.len(), 1);
    assert!(Arc::ptr_eq(&pending[&peer_key], &peer_flag));
    Ok(())
}
