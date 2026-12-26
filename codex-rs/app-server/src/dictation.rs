//! One human dictation per control-socket connection. Audio and interim
//! transcripts never enter the thread, the RPC logs or the model context.
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use base64::Engine;
use codex_protocol::ThreadId;
use codex_websocket_client::{WebSocketConnection, WebSocketConnector};
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message as ProviderMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::{ResourceState, check_protocol_header, error_response};
use crate::request_processors::ThreadRequestProcessor;

const FAILURE: &str = "ChatGPT dictation failed. Check your connection and account access.";
const SIGN_IN: &str = "Dictation requires a ChatGPT sign-in and the OpenAI profile.";
const INVALID: &str = "Invalid dictation request.";
const MAX_AUDIO: usize = 16000 * 2 * 210;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Target {
    Thread { thread: String },
    Draft { profile: Option<String> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    audio: Option<String>,
    #[serde(default)]
    stop: bool,
}

#[tracing::instrument(skip_all)]
pub(super) async fn upgrade(
    State(state): State<ResourceState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(response) = check_protocol_header(&headers) {
        return response;
    }
    let Some(processor) = state.thread_processor.get().cloned() else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "App server is still starting.",
        );
    };
    ws.protocols(["mekugi.dictation.v1"])
        .max_message_size(32 << 10)
        .on_upgrade(move |mut socket| async move {
            let result = timeout(Duration::from_secs(240), session(&mut socket, &processor))
                .await
                .unwrap_or(Err("Dictation timed out."));
            if let Err(message) = result {
                let _ = emit(&mut socket, json!({"failure":message})).await;
            }
        })
}

#[tracing::instrument(skip_all)]
async fn open(processor: &ThreadRequestProcessor, target: Target) -> Result<WebSocketConnection> {
    let config = match target {
        Target::Thread { thread: id } => {
            let id = ThreadId::from_string(&id).map_err(|_| INVALID)?;
            processor
                .thread_manager
                .get_thread(id)
                .await
                .map_err(|_| "The dictation thread is no longer active.")?
                .config()
                .await
        }
        Target::Draft {
            profile: Some(name),
        } => {
            let config = processor
                .config_manager
                .load_profile_config(&name)
                .await
                .map_err(|_| SIGN_IN)?;
            if let Some(family) = &config.family {
                family
                    .initialize_credentials(&config)
                    .await
                    .map_err(|_| SIGN_IN)?;
            }
            Arc::new(config)
        }
        Target::Draft { profile: None } => Arc::new(
            processor
                .config_manager
                .load_latest_config(None)
                .await
                .map_err(|_| SIGN_IN)?,
        ),
    };
    if !crate::auth_mode::uses_codex_account_rate_limits(&config)
        || !config
            .features
            .enabled(codex_features::Feature::InAppDictation)
    {
        return Err(SIGN_IN);
    }
    let manager = processor.thread_manager.auth_for_config(&config);
    let (auth, factory) = manager
        .auth_with_http_client_factory()
        .await
        .ok_or(SIGN_IN)?;
    if !auth.is_chatgpt_auth() {
        return Err(SIGN_IN);
    }
    let runtime = processor
        .thread_manager
        .runtime_auth_for_config(&config)
        .map_err(|_| SIGN_IN)?;
    let mut url = url::Url::parse(&config.chatgpt_base_url).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || !url
            .host_str()
            .is_some_and(codex_http_client::is_allowed_chatgpt_host)
    {
        return Err(SIGN_IN);
    }
    url.set_path(&format!(
        "{}/dictation/stream",
        url.path().trim_end_matches('/')
    ));
    url.set_query(Some("dictation_surface=composer&client_type=desktop"));
    url.set_scheme("wss").map_err(|()| INVALID)?;
    let mut request = url.as_str().into_client_request().map_err(|_| INVALID)?;
    let headers = request.headers_mut();
    headers.insert(
        "User-Agent",
        codex_login::default_client::get_codex_user_agent()
            .parse()
            .map_err(|_| INVALID)?,
    );
    let resolved =
        codex_model_provider::auth_provider_for_request(&auth, runtime.as_ref(), headers)
            .await
            .map_err(|_| SIGN_IN)?;
    let factory = resolved
        .bind_http_client_factory(factory)
        .map_err(|_| SIGN_IN)?;
    *headers = resolved
        .auth
        .apply_auth_headers(std::mem::take(headers))
        .await
        .map_err(|_| SIGN_IN)?;
    resolved.validate_headers(headers).map_err(|_| SIGN_IN)?;
    let connector = WebSocketConnector::new(&factory)
        .map_err(|_| FAILURE)?
        .with_tcp_nodelay();
    let (connection, _) = connector
        .connect(
            request,
            WebSocketConfig::default().max_message_size(Some(256 << 10)),
        )
        .await
        .map_err(|_| FAILURE)?;
    Ok(connection)
}

#[tracing::instrument(skip_all)]
async fn emit(socket: &mut WebSocket, event: Value) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(event.to_string().into())),
    )
    .await
    .map_err(|_| FAILURE)?
    .map_err(|_| FAILURE)
}

#[tracing::instrument(skip_all)]
async fn send(server: &mut WebSocketConnection, event: Value) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        server.send(ProviderMessage::Text(event.to_string().into())),
    )
    .await
    .map_err(|_| FAILURE)?
    .map_err(|_| FAILURE)
}

#[derive(Default)]
struct Utterance {
    id: String,
    revision: u64,
    text: String,
    finalized: bool,
}

#[derive(Default)]
struct Draft(Vec<Utterance>);

impl Draft {
    fn update(&mut self, kind: &str, event: &Value) -> Result<()> {
        let id = event["utterance_id"].as_str().ok_or(FAILURE)?;
        let index = match self.0.iter().position(|u| u.id == id) {
            Some(index) => index,
            None => {
                if self.0.len() >= 1024 || id.len() > 256 {
                    return Err(FAILURE);
                }
                self.0.push(Utterance {
                    id: id.to_owned(),
                    ..Default::default()
                });
                self.0.len() - 1
            }
        };
        if kind == "speech.started" {
            return Ok(());
        }
        let utterance = &mut self.0[index];
        let revision = event["revision"].as_u64().ok_or(FAILURE)?;
        let final_text = kind == "transcript.final";
        if (final_text && !utterance.finalized)
            || (revision >= utterance.revision && (final_text || !utterance.finalized))
        {
            utterance.revision = revision;
            utterance.text = event["text"].as_str().ok_or(FAILURE)?.trim().to_owned();
            utterance.finalized = final_text;
        }
        Ok(())
    }

    fn text(&self, finished: bool) -> Result<String> {
        let mut text = String::new();
        for u in &self.0 {
            if u.text.is_empty() || (finished && !u.finalized) {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&u.text);
            if text.len() > 64 << 10 {
                return Err(FAILURE);
            }
        }
        Ok(text)
    }
}

#[tracing::instrument(skip_all)]
async fn session(socket: &mut WebSocket, processor: &ThreadRequestProcessor) -> Result<()> {
    let Ok(Some(Ok(Message::Text(data)))) = timeout(Duration::from_secs(10), socket.recv()).await
    else {
        return Err(INVALID);
    };
    let target: Target = serde_json::from_str(&data).map_err(|_| INVALID)?;
    let mut server = tokio::select! {
        result = timeout(Duration::from_secs(15), open(processor, target)) => result.map_err(|_| FAILURE)??,
        _ = socket.recv() => return Ok(()),
    };
    let start = json!({
        "type": "session.start",
        "dictation_session_id": uuid::Uuid::new_v4().to_string(),
        "attempt_id": uuid::Uuid::new_v4().to_string(),
        "config": {
            "input_audio_format": "pcm16",
            "sample_rate_hz": 16000,
            "num_channels": 1,
            "max_buffer_size_bytes": 4194304,
            "max_utterance_duration_ms": 30000,
            "session_ttl_ms": 300000,
            "provider_mode": "streaming_sse",
            "transcript_delivery_mode": "segment",
            "vad": {
                "type": "server_vad",
                "threshold": 0.5,
                "prefix_padding_ms": 300,
                "silence_duration_ms": 500
            }
        }
    });
    send(&mut server, start).await?;
    let mut draft = Draft::default();
    let mut ready = false;
    let mut closing = false;
    let mut total = 0;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let next = tokio::select! {
            () = tokio::time::sleep_until(deadline) => return Err("Dictation timed out."),
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else { return Ok(()) };
                match message {
                    Message::Text(data) if ready && !closing => {
                        let frame: Frame = serde_json::from_str(&data).map_err(|_| INVALID)?;
                        closing = frame.forward(&mut server, &mut total).await?;
                        if closing {
                            deadline = tokio::time::Instant::now() + Duration::from_secs(15);
                        }
                    }
                    Message::Close(_) => return Ok(()),
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => return Err(INVALID),
                }
                continue;
            }
            incoming = server.next() => incoming,
        };
        let data = match next {
            Some(Ok(ProviderMessage::Text(data))) => data,
            Some(Ok(ProviderMessage::Ping(_) | ProviderMessage::Pong(_))) => continue,
            _ => return Err(FAILURE),
        };
        let event: Value = serde_json::from_str(&data).map_err(|_| FAILURE)?;
        let kind = event["type"].as_str().ok_or(FAILURE)?;
        match kind {
            "session.started" if !ready => {
                ready = true;
                deadline = tokio::time::Instant::now() + Duration::from_secs(225);
                emit(socket, json!({"ready": true})).await?;
            }
            "speech.started" | "transcript.segment" | "transcript.final" => {
                draft.update(kind, &event)?;
                if kind != "speech.started" {
                    emit(socket, json!({"text": draft.text(false)?})).await?;
                }
            }
            "session.updated" if event["session"]["status"] == "closed" && closing => {
                return emit(socket, json!({"done": true, "text": draft.text(true)?})).await;
            }
            "session.error" | "transcript.failed" | "session.stop_requested" => {
                return Err(FAILURE);
            }
            _ => {}
        }
    }
}

impl Frame {
    #[tracing::instrument(skip_all)]
    async fn forward(self, server: &mut WebSocketConnection, total: &mut usize) -> Result<bool> {
        match (self.stop, self.audio) {
            (true, None) => {
                send(server, json!({"type": "session.close"})).await?;
                Ok(true)
            }
            (false, Some(audio)) => {
                *total = audio_bytes(&audio, *total)?;
                send(server, json!({"type": "audio.append", "audio": audio})).await?;
                Ok(false)
            }
            _ => Err(INVALID),
        }
    }
}

fn audio_bytes(audio: &str, total: usize) -> Result<usize> {
    let pcm = base64::engine::general_purpose::STANDARD
        .decode(audio)
        .map_err(|_| INVALID)?;
    if pcm.is_empty() || !pcm.len().is_multiple_of(2) || total + pcm.len() > MAX_AUDIO {
        return Err(INVALID);
    }
    Ok(total + pcm.len())
}

#[cfg(test)]
#[path = "dictation_tests.rs"]
mod tests;
