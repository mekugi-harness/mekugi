//! Shared host session for MCP servers that publish receipts at each observation.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::Weak;

use crate::CellId;
use crate::CodeModeOutputTruncation;
use crate::CodeModeSession;
use crate::CodeModeSessionDelegate;
use crate::CodeModeSessionOptions;
use crate::CodeModeSessionProvider;
use crate::ExecAttempt;
use crate::ExecRecovery;
use crate::RuntimeResponse;
use crate::TerminateRequest;
use crate::ToolDefinition;
use crate::WaitOutcome;
use crate::WaitRequest;

/// The host owns running and buffered cells. This index lets a wait borrow
/// their receipt recorder without extending abandoned callbacks' lifetimes.
pub struct McpSession<D> {
    session: Arc<dyn CodeModeSession>,
    pub recovery: ExecRecovery,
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
            recovery: Default::default(),
            delegates: Mutex::default(),
        })
    }

    fn delegates(&self) -> MutexGuard<'_, HashMap<CellId, Weak<D>>> {
        self.delegates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn active_count(&self) -> usize {
        self.delegates()
            .values()
            .filter(|d| d.strong_count() != 0)
            .count()
    }

    #[tracing::instrument(skip_all)]
    pub async fn execute(
        &self,
        mut attempt: ExecAttempt,
        enabled_tools: Vec<ToolDefinition>,
        delegate: Arc<D>,
    ) -> Result<RuntimeResponse, String> {
        let cell = self
            .recovery
            .start(
                self.session.as_ref(),
                &mut attempt,
                /*trace_source*/ false,
                enabled_tools,
                /*fs_pauses_cell_deadline*/ true,
                delegate.clone(),
                None,
            )
            .await?;
        let id = cell.cell_id.clone();
        {
            let mut delegates = self.delegates();
            delegates.retain(|_, d| d.strong_count() != 0);
            delegates.insert(id.clone(), Arc::downgrade(&delegate));
        }
        let mut response = cell.initial_response().await;
        self.observe_cell(&id, Some(attempt), response.as_mut().ok());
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
        let delegate = self.delegates().get(&id).and_then(Weak::upgrade);
        let mut outcome = if terminate {
            self.session
                .terminate(TerminateRequest {
                    cell_id: request.cell_id,
                    max_output_tokens: request.max_output_tokens,
                })
                .await?
        } else {
            self.session.wait(request, None).await?
        };
        let response = match &mut outcome {
            WaitOutcome::LiveCell(response) => Some(response),
            WaitOutcome::MissingCell(_) => None,
        };
        let delegate = response.as_ref().and(delegate);
        self.observe_cell(&id, None, response);
        Ok((outcome, delegate))
    }

    fn observe_cell(
        &self,
        id: &CellId,
        initial: Option<ExecAttempt>,
        response: Option<&mut RuntimeResponse>,
    ) {
        if let Some(response) = response {
            // MCP renders errors separately from the host-budgeted body.
            if let Some(hint) = self.recovery.observe(initial, response, || ())
                && let RuntimeResponse::Result {
                    error_text: Some(error),
                    ..
                } = response
            {
                error.push_str(&hint);
            }
            if matches!(response, RuntimeResponse::Yielded { .. }) {
                return;
            }
        }
        self.delegates().remove(id);
    }

    #[tracing::instrument(skip_all)]
    pub async fn shutdown(&self) -> Result<(), String> {
        self.recovery.clear();
        self.session.shutdown().await
    }
}
