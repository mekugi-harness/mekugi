use codex_code_mode_protocol::CodeModePreviewFs;
use codex_code_mode_protocol::grpc;
use codex_code_mode_protocol::grpc::preview_request::Input;
use futures::SinkExt;
use futures::StreamExt;
use futures::channel::mpsc;
use futures::stream;

use super::GrpcCodeModeSessionProvider;

#[tracing::instrument(name = "code_mode.grpc.preview", level = "debug", skip_all)]
pub(super) async fn evaluate(
    provider: &GrpcCodeModeSessionProvider,
    source: String,
    fs: &mut dyn CodeModePreviewFs,
) -> Result<(), String> {
    let connection = provider.transport.connection().await?;
    let (mut send, replies) = mpsc::channel(1);
    let requests = stream::iter([grpc::PreviewRequest {
        input: Some(Input::Source(source)),
    }])
    .chain(replies);
    let mut operations = connection
        .preview()
        .preview(requests)
        .await
        .map_err(|err| err.to_string())?
        .into_inner();
    while let Some(op) = operations.message().await.map_err(|err| err.to_string())? {
        let op = serde_json::from_slice(&op.fs_op_json).map_err(|err| err.to_string())?;
        let Some(reply) = fs.apply(op).await? else {
            // Dropping both halves stops the worker before it returns into JS.
            return Ok(());
        };
        let bytes = serde_json::to_vec(&reply).map_err(|err| err.to_string())?;
        send.send(grpc::PreviewRequest {
            input: Some(Input::FsReplyJson(bytes)),
        })
        .await
        .map_err(|err| err.to_string())?;
    }
    Ok(())
}
