use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use anyhow::Result;
use axum::extract::Request;
use axum::routing::post;
use codex_code_mode_protocol::grpc::HostProcess;
use codex_code_mode_protocol::grpc::HostRole;
use codex_code_mode_protocol::grpc::PREVIEW_RPC_PATH;
use codex_code_mode_protocol::grpc::code_mode_host_server::CodeModeHostServer;
use codex_code_mode_protocol::host::MAX_FRAME_BYTES;
use tonic::body::Body;
use tonic::service::Routes;

use crate::grpc_transport;

pub const DEFAULT_LISTEN_URL: &str = "grpc+stdio://";

#[derive(Debug, Clone, Eq, PartialEq)]
enum ListenTransport {
    GrpcStdio,
    Grpc(SocketAddr),
}

pub(crate) async fn run_transport(
    listen_url: &str,
    host: crate::GrpcCodeModeHost,
    preview_program: Option<PathBuf>,
) -> Result<()> {
    let transport = parse_listen_url(listen_url)?;
    let mut service = CodeModeHostServer::new(host)
        .max_decoding_message_size(MAX_FRAME_BYTES)
        .max_encoding_message_size(MAX_FRAME_BYTES);
    if matches!(transport, ListenTransport::Grpc(_)) {
        service = service.send_compressed(tonic::codec::CompressionEncoding::Zstd);
    }
    let mut routes = Routes::new(service);
    if let Some(program) = preview_program {
        let worker = Arc::new(HostProcess::new(program, HostRole::Preview));
        // Forward this single HTTP/2 stream, including trailers and cancellation.
        // The live host does not decode preview operations or allocate an isolate.
        let router = routes.into_axum_router().route(
            PREVIEW_RPC_PATH,
            post(move |request: Request| {
                let worker = Arc::clone(&worker);
                async move {
                    worker
                        .send(request.map(Body::new))
                        .await
                        .unwrap_or_else(tonic::Status::into_http)
                }
            }),
        );
        routes = router.into();
    }
    match transport {
        ListenTransport::GrpcStdio => crate::grpc_stdio::run(routes).await,
        ListenTransport::Grpc(bind_address) => {
            grpc_transport::run_tcp_listener(bind_address, routes).await
        }
    }
}

fn parse_listen_url(listen_url: &str) -> Result<ListenTransport> {
    if matches!(listen_url, "grpc+stdio://" | "stdio" | "stdio://") {
        return Ok(ListenTransport::GrpcStdio);
    }

    if let Some(socket_addr) = listen_url.strip_prefix("grpc://") {
        return socket_addr
            .parse::<SocketAddr>()
            .map(ListenTransport::Grpc)
            .with_context(|| {
                format!("invalid gRPC --listen URL `{listen_url}`; expected `grpc://IP:PORT`")
            });
    }

    anyhow::bail!(
        "unsupported --listen URL `{listen_url}`; expected `grpc://IP:PORT`, `grpc+stdio://`, `stdio`, or `stdio://`"
    );
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
