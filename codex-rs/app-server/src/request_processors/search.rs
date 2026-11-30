use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use crate::error_code::internal_error;
use crate::error_code::invalid_request;
use crate::fuzzy_file_search::FuzzyFileSearchMode;
use crate::fuzzy_file_search::FuzzyFileSearchSession;
use crate::fuzzy_file_search::run_fuzzy_file_search;
use crate::fuzzy_file_search::start_fuzzy_file_search_session;
use crate::outgoing_message::OutgoingMessageSender;
use codex_app_server_protocol::FuzzyFileSearchParams;
use codex_app_server_protocol::FuzzyFileSearchResponse;
use codex_app_server_protocol::FuzzyFileSearchSessionStartParams;
use codex_app_server_protocol::FuzzyFileSearchSessionStartResponse;
use codex_app_server_protocol::FuzzyFileSearchSessionStopParams;
use codex_app_server_protocol::FuzzyFileSearchSessionStopResponse;
use codex_app_server_protocol::FuzzyFileSearchSessionUpdateParams;
use codex_app_server_protocol::FuzzyFileSearchSessionUpdateResponse;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_transport::ConnectionId;
use tokio::sync::Mutex;

struct FuzzySearchSessionEntry {
    connection_id: ConnectionId,
    session: FuzzyFileSearchSession,
}

#[derive(Clone)]
pub(crate) struct SearchRequestProcessor {
    outgoing: Arc<OutgoingMessageSender>,
    pending_fuzzy_searches: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    fuzzy_search_sessions: Arc<Mutex<HashMap<String, FuzzySearchSessionEntry>>>,
}

impl SearchRequestProcessor {
    pub(crate) fn new(outgoing: Arc<OutgoingMessageSender>) -> Self {
        Self {
            outgoing,
            pending_fuzzy_searches: Arc::new(Mutex::new(HashMap::new())),
            fuzzy_search_sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) async fn fuzzy_file_search(
        &self,
        params: FuzzyFileSearchParams,
        mode: FuzzyFileSearchMode,
    ) -> Result<FuzzyFileSearchResponse, JSONRPCErrorError> {
        let FuzzyFileSearchParams {
            query,
            roots,
            cancellation_token,
        } = params;

        let cancel_flag = match cancellation_token.clone() {
            Some(token) => {
                let mut pending_fuzzy_searches = self.pending_fuzzy_searches.lock().await;
                // if a cancellation_token is provided and a pending_request exists for
                // that token, cancel it
                if let Some(existing) = pending_fuzzy_searches.get(&token) {
                    existing.store(true, Ordering::Relaxed);
                }
                let flag = Arc::new(AtomicBool::new(false));
                pending_fuzzy_searches.insert(token.clone(), flag.clone());
                flag
            }
            None => Arc::new(AtomicBool::new(false)),
        };

        let results = if query.is_empty()
            && !matches!(mode, FuzzyFileSearchMode::WorkspaceIncludingIgnored)
        {
            Vec::new()
        } else {
            run_fuzzy_file_search(query, roots, cancel_flag.clone(), mode).await
        };

        if let Some(token) = cancellation_token {
            let mut pending_fuzzy_searches = self.pending_fuzzy_searches.lock().await;
            if let Some(current_flag) = pending_fuzzy_searches.get(&token)
                && Arc::ptr_eq(current_flag, &cancel_flag)
            {
                pending_fuzzy_searches.remove(&token);
            }
        }

        Ok(FuzzyFileSearchResponse { files: results })
    }

    pub(crate) async fn fuzzy_file_search_session_start_response(
        &self,
        connection_id: ConnectionId,
        params: FuzzyFileSearchSessionStartParams,
    ) -> Result<FuzzyFileSearchSessionStartResponse, JSONRPCErrorError> {
        let FuzzyFileSearchSessionStartParams { session_id, roots } = params;
        if session_id.is_empty() {
            return Err(invalid_request("sessionId must not be empty"));
        }

        let session =
            start_fuzzy_file_search_session(session_id.clone(), roots, self.outgoing.clone())
                .map_err(|err| {
                    internal_error(format!("failed to start fuzzy file search session: {err}"))
                })?;
        let replaced = self.fuzzy_search_sessions.lock().await.insert(
            session_id,
            FuzzySearchSessionEntry {
                connection_id,
                session,
            },
        );
        // Drop any replaced session outside the lock so worker teardown does not stall other callers.
        drop(replaced);
        Ok(FuzzyFileSearchSessionStartResponse {})
    }

    pub(crate) async fn fuzzy_file_search_session_update_response(
        &self,
        params: FuzzyFileSearchSessionUpdateParams,
    ) -> Result<FuzzyFileSearchSessionUpdateResponse, JSONRPCErrorError> {
        let FuzzyFileSearchSessionUpdateParams { session_id, query } = params;
        let found = {
            let sessions = self.fuzzy_search_sessions.lock().await;
            if let Some(entry) = sessions.get(&session_id) {
                entry.session.update_query(query);
                true
            } else {
                false
            }
        };
        if !found {
            return Err(invalid_request(format!(
                "fuzzy file search session not found: {session_id}"
            )));
        }

        Ok(FuzzyFileSearchSessionUpdateResponse {})
    }

    pub(crate) async fn fuzzy_file_search_session_stop(
        &self,
        params: FuzzyFileSearchSessionStopParams,
    ) -> Result<FuzzyFileSearchSessionStopResponse, JSONRPCErrorError> {
        let FuzzyFileSearchSessionStopParams { session_id } = params;
        let removed = self.fuzzy_search_sessions.lock().await.remove(&session_id);
        drop(removed);

        Ok(FuzzyFileSearchSessionStopResponse {})
    }

    pub(crate) async fn connection_closed(&self, connection_id: ConnectionId) {
        let removed: Vec<FuzzySearchSessionEntry> = {
            let mut sessions = self.fuzzy_search_sessions.lock().await;
            let session_ids: Vec<String> = sessions
                .iter()
                .filter_map(|(session_id, entry)| {
                    (entry.connection_id == connection_id).then(|| session_id.clone())
                })
                .collect();
            session_ids
                .into_iter()
                .filter_map(|session_id| sessions.remove(&session_id))
                .collect()
        };
        drop(removed);
    }
}

#[cfg(test)]
mod tests {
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
}
