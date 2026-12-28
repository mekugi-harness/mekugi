//! Shared host session for MCP servers that publish receipts at each observation.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::Weak;

use crate::CellId;
use crate::CodeModeOutputTruncation;
use crate::CodeModeSession;
use crate::CodeModeSessionDelegate;
use crate::CodeModeSessionOptions;
use crate::CodeModeSessionProvider;
use crate::ExecuteRequest;
use crate::RuntimeResponse;
use crate::TerminateRequest;
use crate::WaitOutcome;
use crate::WaitRequest;

/// The host owns running and buffered cells. This index lets a wait borrow
/// their receipt recorder without extending abandoned callbacks' lifetimes.
pub struct McpSession<D> {
    session: Arc<dyn CodeModeSession>,
    delegates: Mutex<HashMap<CellId, Weak<D>>>,
}

impl<D: CodeModeSessionDelegate + 'static> McpSession<D> {
    #[tracing::instrument(skip_all)]
    pub async fn open(provider: &dyn CodeModeSessionProvider) -> Result<Self, String> {
        let session = provider
            .create_session_with_options(CodeModeSessionOptions {
                output_truncation: CodeModeOutputTruncation::Server,
                heartbeat_interval_s: 15,
                ..CodeModeSessionOptions::default()
            })
            .await?;
        Ok(Self {
            session,
            delegates: Mutex::default(),
        })
    }

    pub fn active_count(&self) -> usize {
        self.delegates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|d| d.strong_count() != 0)
            .count()
    }

    #[tracing::instrument(skip_all)]
    pub async fn execute(
        &self,
        request: ExecuteRequest,
        delegate: Arc<D>,
    ) -> Result<RuntimeResponse, String> {
        let cell = self
            .session
            .execute(request, delegate.clone(), None)
            .await?;
        let id = cell.cell_id.clone();
        {
            let mut delegates = self
                .delegates
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            delegates.retain(|_, d| d.strong_count() != 0);
            delegates.insert(id.clone(), Arc::downgrade(&delegate));
        }
        let response = cell.initial_response().await;
        if !matches!(response, Ok(RuntimeResponse::Yielded { .. })) {
            self.delegates
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        }
        response
    }

    /// Acquire the delegate before waiting: delivery of the last result can
    /// close the cell and release the host's reference before the RPC returns.
    #[tracing::instrument(skip_all)]
    pub async fn observe(
        &self,
        request: WaitRequest,
        terminate: bool,
    ) -> Result<(WaitOutcome, Option<Arc<D>>), String> {
        let id = request.cell_id.clone();
        let delegate = self
            .delegates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .and_then(Weak::upgrade);
        let outcome = if terminate {
            self.session
                .terminate(TerminateRequest {
                    cell_id: request.cell_id,
                    max_output_tokens: request.max_output_tokens,
                })
                .await?
        } else {
            self.session.wait(request, None).await?
        };
        if !matches!(
            outcome,
            WaitOutcome::LiveCell(RuntimeResponse::Yielded { .. })
        ) {
            self.delegates
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        }
        let delegate = match outcome {
            WaitOutcome::LiveCell(_) => delegate,
            WaitOutcome::MissingCell(_) => None,
        };
        Ok((outcome, delegate))
    }

    #[tracing::instrument(skip_all)]
    pub async fn shutdown(&self) -> Result<(), String> {
        self.session.shutdown().await
    }
}
