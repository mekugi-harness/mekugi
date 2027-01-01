//! Authenticated private HTTP hop from the Gemini MCP gateway. No session,
//! tool registry, executor or retry loop lives here. Only the ticket's native
//! turn can admit a call, run it and deliver the result.

mod tools;

use std::future::Future;
use std::future::IntoFuture;
use std::net::IpAddr;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;

use anyhow::Context;
use anyhow::ensure;
use axum::Extension;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::Uri;
use axum::middleware::Next;
use axum::middleware::from_fn_with_state;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codex_code_mode::devbox::Reply;
use codex_code_mode::devbox::Request as TurnRequest;
use hmac::Hmac;
use hmac::Mac;
use serde_json::json;
use sha2::Sha256;
use tokio::net::TcpListener;
use tokio::signal::unix::SignalKind;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio::time::timeout_at;
use uuid::Uuid;

use crate::code_mode_mcp::check_auth;

const TOKEN_ENV: &str = "MEKUGI_TURN_BRIDGE_TOKEN";
const MAX_REQUEST_TIME: Duration = Duration::from_secs(24);
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
type Failure = (StatusCode, &'static str);

struct Bridge {
    bearer: String,
    cells: Hmac<Sha256>,
    slots: Semaphore,
}

// Raw V8 cell IDs are session-local counters. Only issue a handle for a
// typed yield, never infer a route from text printed by JavaScript.
impl Bridge {
    fn cell_mac(&self, ticket: Uuid, raw: &str) -> Hmac<Sha256> {
        self.cells
            .clone()
            .chain_update(ticket.as_bytes())
            .chain_update(raw.as_bytes())
    }

    fn open_cell(&self, ticket: Uuid, handle: &str) -> Option<String> {
        let (raw, tag) = handle.rsplit_once('.')?;
        let tag = URL_SAFE_NO_PAD.decode(tag).ok()?;
        self.cell_mac(ticket, raw).verify_slice(&tag).ok()?;
        Some(raw.to_owned())
    }

    fn bind_cell(&self, ticket: Uuid, reply: &mut Reply) {
        if let Some(raw) = reply.yielded.take() {
            let tag = self.cell_mac(ticket, &raw).finalize().into_bytes();
            let handle = format!("{raw}.{}", URL_SAFE_NO_PAD.encode(tag));
            let header = format!("Script running with cell ID {raw}");
            let body = reply.text.strip_prefix(&header).unwrap_or(&reply.text);
            reply.text = format!("Script running with cell ID {handle}{body}");
            reply.yielded = Some(handle);
        }
    }
}

fn private_address(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            ip.is_private() || ip.is_loopback() || matches!(ip.octets(), [100, 64..=127, _, _])
        }
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback(),
    }
}

/// Run only the private bridge, not an app-server RPC or MCP listener.
#[tracing::instrument(skip_all)]
pub fn devbox_tool_specs() -> serde_json::Value {
    tools::specs()
}

pub async fn run_turn_bridge(listen: SocketAddr) -> anyhow::Result<()> {
    ensure!(
        private_address(listen.ip()),
        "Bind the turn bridge to a private or Tailscale address."
    );
    let token = std::env::var(TOKEN_ENV).context(TOKEN_ENV)?;
    let app = router(token)?;
    let listener = TcpListener::bind(listen)
        .await
        .context("bind turn bridge")?;
    let mut term = tokio::signal::unix::signal(SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(SignalKind::interrupt())?;
    eprintln!("Turn bridge listening on {}", listener.local_addr()?);
    serve_turn_bridge(
        listener,
        app,
        async move {
            tokio::select! {
                _ = term.recv() => (),
                _ = interrupt.recv() => (),
            }
        },
        SHUTDOWN_DRAIN_TIMEOUT,
    )
    .await
}

#[tracing::instrument(skip_all)]
async fn serve_turn_bridge<F>(
    listener: TcpListener,
    app: Router,
    shutdown: F,
    drain_timeout: Duration,
) -> anyhow::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (drain_tx, drain_rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = std::pin::pin!(
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown.await;
                let _ = drain_tx.send(());
            })
            .into_future()
    );
    tokio::select! {
        res = &mut server => res.context("serve turn bridge"),
        _ = drain_rx => match tokio::time::timeout(drain_timeout, server).await {
            Ok(res) => res.context("serve turn bridge"),
            Err(_) => Ok(()),
        },
    }
}

fn router(token: String) -> anyhow::Result<Router> {
    ensure!(
        token.len() >= 32 && token.bytes().all(|byte| byte.is_ascii_graphic()),
        "{TOKEN_ENV} requires at least 32 non-space ASCII characters"
    );
    let bridge = Arc::new(Bridge {
        cells: Hmac::<Sha256>::new_from_slice(token.as_bytes())?,
        bearer: token,
        slots: Semaphore::new(32),
    });
    Ok(Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/tool-specs", get(|| async { Json(tools::specs()) }))
        .route("/exec", post(forward))
        .route("/wait", post(forward))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(from_fn_with_state(Arc::clone(&bridge), admit))
        .with_state(bridge))
}

#[tracing::instrument(skip_all)]
async fn admit(State(bridge): State<Arc<Bridge>>, mut req: Request, next: Next) -> Response {
    if !check_auth(req.headers(), Some(&bridge.bearer)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(_permit) = bridge.slots.try_acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Start both clocks before the body is read. Leave a second for a
    // reply so a buffered socket request cannot start after HTTP timeout.
    let deadline = Instant::now() + MAX_REQUEST_TIME;
    req.extensions_mut()
        .insert(deadline - Duration::from_secs(1));
    timeout_at(deadline, next.run(req))
        .await
        .unwrap_or_else(|_| {
            (
                StatusCode::GATEWAY_TIMEOUT,
                "Turn response timed out; do not resubmit the operation.",
            )
                .into_response()
        })
}

#[tracing::instrument(skip_all)]
async fn forward(
    State(bridge): State<Arc<Bridge>>,
    Extension(latest_start): Extension<Instant>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Reply>, Failure> {
    let id = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::try_parse(value).ok())
        .ok_or((StatusCode::BAD_REQUEST, "Missing or invalid request ID."))?;
    // Use a wall-clock expiry across the local Unix socket.
    let expires = SystemTime::now() + latest_start.saturating_duration_since(Instant::now());
    let request = TurnRequest::new(id, &body, expires);
    let (ticket, call) = tools::parse(&bridge, uri.path(), request, &body)
        .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    let mut reply = call.invoke(ticket).await.map_err(|_| {
        (
            StatusCode::GONE,
            "Mekugi turn unavailable or interrupted. No standalone execution.",
        )
    })?;
    bridge.bind_cell(ticket, &mut reply);
    Ok(Json(reply))
}

#[cfg(test)]
#[path = "turn_bridge_tests.rs"]
mod tests;
