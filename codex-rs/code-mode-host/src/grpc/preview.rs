//! Replay runs only in a dedicated host process. Revisions share its HTTP/2
//! connection and V8 initialization, not their isolates or callback streams.

use std::sync::Arc;

use codex_code_mode_protocol::grpc as proto;
use codex_code_mode_protocol::grpc::code_mode_preview_server::CodeModePreview;
use codex_code_mode_protocol::grpc::preview_request::Input;
use codex_code_mode_protocol::host::PREVIEW_TIMEOUT;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tonic::Request;
use tonic::Response;
use tonic::Status;
use tonic::Streaming;

use super::GrpcFuture;
use super::GrpcStream;

pub(crate) struct PreviewService(Arc<Semaphore>);

impl PreviewService {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Semaphore::new(4)))
    }

    #[tracing::instrument(name = "code_mode_host.preview", level = "debug", skip_all)]
    async fn start(
        &self,
        mut requests: Streaming<proto::PreviewRequest>,
    ) -> Result<Response<GrpcStream<proto::PreviewOperation>>, Status> {
        let slot = self
            .0
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("code-mode preview is busy"))?;
        let deadline = tokio::time::Instant::now() + PREVIEW_TIMEOUT;
        let source = tokio::time::timeout_at(deadline, requests.message())
            .await
            .map_err(|_| Status::deadline_exceeded("preview source did not arrive"))??;
        let Some(proto::PreviewRequest {
            input: Some(Input::Source(source)),
            stored_values,
        }) = source
        else {
            return Err(Status::invalid_argument("missing preview source"));
        };
        let (operations, mut calls) = mpsc::channel(1);
        let (send, receive) = mpsc::channel(1);
        let token = CancellationToken::new();
        let cancel_on_drop = token.clone().drop_guard();
        let evaluation = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            codex_code_mode_runtime::replay_source(
                &source,
                stored_values.map(|snapshot| snapshot.values_json),
                move |op| {
                    let (reply, response) = oneshot::channel();
                    operations.blocking_send((op, reply)).ok()?;
                    response.blocking_recv().ok()
                },
                token,
            )
        });
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                () = send.closed() => Err(Status::cancelled("preview closed")),
                () = tokio::time::sleep_until(deadline) => Err(Status::deadline_exceeded("preview exceeded its deadline")),
                result = relay_calls(&mut calls, &mut requests, &send) => result,
            };
            // Disconnects interrupt running JS. Natural callback stream EOF
            // does not cancel a worker that is finishing normally.
            drop(calls);
            if result.is_err() {
                drop(cancel_on_drop);
            }
            let evaluated = evaluation
                .await
                .map_err(|err| Status::internal(err.to_string()))
                .and_then(|result| result.map_err(Status::aborted));
            if let Err(status) = result.and(evaluated) {
                let _ = send.send(Err(status)).await;
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(receive))))
    }
}

async fn relay_calls(
    calls: &mut mpsc::Receiver<(Value, oneshot::Sender<String>)>,
    requests: &mut Streaming<proto::PreviewRequest>,
    send: &mpsc::Sender<Result<proto::PreviewOperation, Status>>,
) -> Result<(), Status> {
    while let Some((op, reply)) = calls.recv().await {
        let fs_op_json =
            serde_json::to_vec(&op).map_err(|err| Status::internal(err.to_string()))?;
        send.send(Ok(proto::PreviewOperation { fs_op_json }))
            .await
            .map_err(|_| Status::cancelled("preview closed"))?;
        let Some(request) = requests.message().await? else {
            return Err(Status::cancelled("preview closed before fs reply"));
        };
        let Some(Input::FsReplyJson(bytes)) = request.input else {
            return Err(Status::invalid_argument("missing preview fs reply"));
        };
        let value =
            String::from_utf8(bytes).map_err(|err| Status::invalid_argument(err.to_string()))?;
        if reply.send(value).is_err() {
            break;
        }
    }
    Ok(())
}

impl CodeModePreview for PreviewService {
    type PreviewStream = GrpcStream<proto::PreviewOperation>;

    fn preview<'a, 'async_trait>(
        &'a self,
        request: Request<Streaming<proto::PreviewRequest>>,
    ) -> GrpcFuture<'async_trait, Self::PreviewStream>
    where
        'a: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(self.start(request.into_inner()))
    }
}
