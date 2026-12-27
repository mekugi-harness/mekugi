//! File uploads and local snapshots share the browser's decoded message budget.
use super::CodexThread;
use super::JSONRPCErrorError;
use super::V2ImageReference;
use super::V2UserInput;
use super::invalid_request;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codex_utils_image::RetainedImages;
use tokio::io::AsyncReadExt;

const TOO_LARGE: &str = "Uploads exceed the 32 MiB limit. Remove files and try again.";

#[tracing::instrument(skip_all)]
pub(in crate::request_processors) async fn prepare_files(
    input: &mut [V2UserInput],
    thread: Option<&CodexThread>,
) -> Result<(), JSONRPCErrorError> {
    if !input.iter().any(|item| {
        matches!(
            item,
            V2UserInput::File { .. } | V2UserInput::LocalFile { .. }
        )
    }) {
        return Ok(());
    }
    let mut remaining = RetainedImages::LIMIT;
    for item in input {
        if let V2UserInput::LocalFile { path } = item {
            let thread = thread
                .ok_or_else(|| invalid_request("Open the thread before attaching a local file."))?;
            let snapshot = thread.config_snapshot().await;
            let unavailable = || invalid_request("The attachment file is unavailable.");
            let (file, metadata) = crate::http_resources::open_thread_file(
                snapshot.cwd().as_path(),
                Some(thread.agent_root_id().into()),
                path,
            )
            .await
            .ok_or_else(unavailable)?;
            if !metadata.is_file() {
                return Err(unavailable());
            }
            if metadata.len() > remaining as u64 {
                return Err(invalid_request(TOO_LARGE));
            }
            let mut bytes = Vec::new();
            file.take(remaining as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| unavailable())?;
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or_else(|| invalid_request(TOO_LARGE))?;
            // Queue editors match the complete path in the [File …] token.
            let name = path.to_str().ok_or_else(unavailable)?.to_owned();
            let url = tokio::task::spawn_blocking(move || {
                codex_utils_image::data_url_from_bytes("application/octet-stream", &bytes)
            })
            .await
            .map_err(|_| unavailable())?;
            *item = V2UserInput::File {
                name,
                url: url.into(),
            };
            continue;
        }
        let url = match item {
            V2UserInput::File { url, .. }
            | V2UserInput::Image {
                image: V2ImageReference::Inline { url },
                ..
            } => url.clone(),
            V2UserInput::Audio {
                audio: codex_app_server_protocol::AudioReference::Inline { url },
            } => url.as_str().into(),
            _ => continue,
        };
        let invalid = || invalid_request("Attachments require an inline base64 data URL.");
        let size = tokio::task::spawn_blocking(move || {
            let (_, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            if data.len() > remaining.div_ceil(3) * 4 {
                return Some(remaining + 1);
            }
            STANDARD.decode(data).ok().map(|bytes| bytes.len())
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(invalid)?;
        remaining = remaining
            .checked_sub(size)
            .ok_or_else(|| invalid_request(TOO_LARGE))?;
    }
    Ok(())
}
