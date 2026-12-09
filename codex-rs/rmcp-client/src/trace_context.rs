//! Carries request-local W3C snapshots through RMCP's background transport queues.
//! Metadata does not retain caller spans or change the SDK's cursor-based cache keys.

use std::future::Future;

use codex_protocol::protocol::W3cTraceContext;
use rmcp::model::CustomRequest;
use rmcp::model::PaginatedRequestParams;
use rmcp::model::RequestMetaObject;
use serde_json::Value;
use tracing::Span;

tokio::task_local! {
    static CURRENT_REQUEST_TRACE: McpRequestTrace;
}

/// A request-scoped W3C fallback for MCP work when no tracing layer is installed.
#[derive(Clone)]
pub struct McpRequestTrace {
    trace: Option<W3cTraceContext>,
    parent: Span,
}

impl McpRequestTrace {
    /// Retains only a valid inbound carrier; active spans take precedence over this fallback.
    pub fn from_w3c(trace: Option<W3cTraceContext>) -> Self {
        Self {
            trace,
            parent: Span::current(),
        }
    }

    /// Captures the fallback for an explicitly spawned child task.
    pub fn current() -> Self {
        Self {
            trace: CURRENT_REQUEST_TRACE
                .try_with(|current| current.trace.clone())
                .unwrap_or_default(),
            parent: Span::current(),
        }
    }

    #[tracing::instrument(name = "mcp.request", parent = &self.parent, skip_all)]
    pub async fn scope<F: Future>(self, future: F) -> F::Output {
        CURRENT_REQUEST_TRACE.scope(self, future).await
    }
}

pub(crate) fn current_w3c_trace_context() -> Option<W3cTraceContext> {
    McpRequestTrace::current().trace
}

pub(crate) fn with_current_trace(mut meta: Option<RequestMetaObject>) -> Option<RequestMetaObject> {
    if let Some(trace) = current_w3c_trace_context() {
        let meta = meta.get_or_insert_default();
        if let Some(traceparent) = trace.traceparent {
            meta.set_traceparent(traceparent);
        }
        // A supplied tracestate must not be paired with a different caller's parent.
        meta.remove("tracestate");
        if let Some(tracestate) = trace.tracestate {
            meta.set_tracestate(tracestate);
        }
    }
    meta
}

pub(crate) fn traced_pagination(
    mut params: Option<PaginatedRequestParams>,
) -> Option<PaginatedRequestParams> {
    let meta = with_current_trace(params.as_mut().and_then(|params| params.meta.take()));
    if params.is_none() && meta.is_none() {
        return None;
    }
    let mut params = params.unwrap_or_default();
    params.meta = meta;
    Some(params)
}

pub(crate) fn traced_custom_request(method: &str, params: Option<Value>) -> CustomRequest {
    let mut request = CustomRequest::new(method, params);
    let existing_meta = request
        .params
        .as_mut()
        .and_then(|params| params.get_mut("_meta"))
        .and_then(Value::as_object_mut)
        .map(std::mem::take)
        .map(RequestMetaObject::from);
    if let Some(meta) = with_current_trace(existing_meta) {
        // Move valid metadata into the canonical SDK extension slot. Otherwise
        // its merge could retain an old params.tracestate beside the new parent.
        request.extensions.insert(meta);
    }
    request
}

#[cfg(test)]
#[path = "trace_context_tests.rs"]
mod tests;
