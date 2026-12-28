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
const GEMINI_FAILURE: &str = "Gemini dictation failed. Check your Gemini cookies and try again.";
const SIGN_IN: &str = "Dictation requires a ChatGPT sign-in and the OpenAI profile.";
const INVALID: &str = "Invalid dictation request.";
const MAX_AUDIO: usize = 16000 * 2 * 210;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Target {
    Thread {
        thread: String,
    },
    Gemini {
        provider: String,
        #[serde(default, rename = "accountId")]
        account_id: Option<String>,
    },
    Draft {
        profile: Option<String>,
    },
}

// Nest the target so older servers reject prewarming instead of starting.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Admission {
    Prewarm { prewarm: Target },
    Immediate(Target),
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
        Target::Gemini { .. } => return Err(GEMINI_FAILURE),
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

impl Admission {
    // Either gate can finish first. Keep polling for disconnect even when
    // Start arrives before the provider handshake completes.
    #[tracing::instrument(skip_all)]
    async fn connect<T, F: Future<Output = Result<T>>>(
        self,
        socket: &mut (impl futures::Stream<Item = std::result::Result<Message, axum::Error>> + Unpin),
        open: impl FnOnce(Target) -> F,
    ) -> Result<Option<T>> {
        let (target, mut waiting) = match self {
            Self::Prewarm { prewarm } => (prewarm, true),
            Self::Immediate(target) => (target, false),
        };
        let opening = open(target);
        tokio::pin!(opening);
        let mut connected = None;
        loop {
            tokio::select! {
                result = &mut opening, if connected.is_none() => connected = Some(result?),
                message = socket.next() => {
                    let Some(Ok(Message::Text(data))) = message else { return Ok(None) };
                    if !waiting || serde_json::from_str::<Value>(&data).map_err(|_| INVALID)? != json!({"start": true}) {
                        return Err(INVALID);
                    }
                    waiting = false;
                }
            }
            if !waiting && connected.is_some() {
                return Ok(connected);
            }
        }
    }
}

async fn resolve_gemini_target(
    processor: &ThreadRequestProcessor,
    target: &Target,
) -> Option<Option<String>> {
    match target {
        Target::Gemini {
            provider,
            account_id,
        } if provider == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID => {
            Some(account_id.clone())
        }
        Target::Thread { thread } => {
            let id = ThreadId::from_string(thread).ok()?;
            let db = processor.state_db()?;
            let ext = db.get_thread_external_backend(id).await.ok().flatten()?;
            (ext.backend_kind == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID)
                .then_some(ext.account_id)
        }
        _ => None,
    }
}

#[tracing::instrument(skip_all)]
async fn gemini_session(
    socket: &mut WebSocket,
    processor: &ThreadRequestProcessor,
    prewarm: bool,
    account_id: Option<String>,
) -> Result<()> {
    if prewarm {
        let Ok(Some(Ok(Message::Text(data)))) =
            timeout(Duration::from_secs(15), socket.recv()).await
        else {
            return Ok(());
        };
        if serde_json::from_str::<Value>(&data).map_err(|_| INVALID)? != json!({"start": true}) {
            return Err(INVALID);
        }
    }
    let session_id = uuid::Uuid::new_v4().to_string();
    let backend = processor.external_backend();
    let mut events = timeout(
        Duration::from_secs(15),
        backend.open_dictation(session_id.clone(), account_id),
    )
    .await
    .map_err(|_| GEMINI_FAILURE)?
    .map_err(|_| GEMINI_FAILURE)?;

    let result = gemini_session_loop(socket, &backend, &session_id, &mut events).await;
    backend.close_dictation(&session_id).await;
    result
}

async fn gemini_session_loop(
    socket: &mut WebSocket,
    backend: &crate::external_backend::ExternalBackendManager,
    session_id: &str,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<
        crate::external_backend::ExternalDictationEvent,
    >,
) -> Result<()> {
    let mut ready = false;
    let mut closing = false;
    let mut total = 0;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return Err("Dictation timed out."),
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else { return Ok(()) };
                match message {
                    Message::Text(data) if ready && !closing => {
                        let frame: Frame = serde_json::from_str(&data).map_err(|_| INVALID)?;
                        match (frame.stop, frame.audio) {
                            (true, None) => {
                                backend
                                    .send_dictation(session_id.to_string(), Vec::new(), true)
                                    .await
                                    .map_err(|_| GEMINI_FAILURE)?;
                                closing = true;
                                deadline = tokio::time::Instant::now() + Duration::from_secs(15);
                            }
                            (false, Some(audio)) => {
                                total = audio_bytes(&audio, total)?;
                                backend
                                    .send_dictation(session_id.to_string(), vec![audio], false)
                                    .await
                                    .map_err(|_| GEMINI_FAILURE)?;
                            }
                            _ => return Err(INVALID),
                        }
                    }
                    Message::Close(_) => return Ok(()),
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => return Err(INVALID),
                }
            }
            incoming = events.recv() => {
                let Some(event) = incoming else { return Err(GEMINI_FAILURE) };
                if event.failure.is_some() {
                    return Err(GEMINI_FAILURE);
                }
                if event.ready && !ready {
                    ready = true;
                    deadline = tokio::time::Instant::now() + Duration::from_secs(225);
                    emit(socket, json!({"ready": true})).await?;
                }
                if event.done {
                    return emit(
                        socket,
                        json!({"done": true, "text": event.text.unwrap_or_default()}),
                    )
                    .await;
                }
                if let Some(text) = event.text {
                    emit(socket, json!({"text": text})).await?;
                }
            }
        }
    }
}

#[tracing::instrument(skip_all)]
async fn session(socket: &mut WebSocket, processor: &ThreadRequestProcessor) -> Result<()> {
    let Ok(Some(Ok(Message::Text(data)))) = timeout(Duration::from_secs(10), socket.recv()).await
    else {
        return Err(INVALID);
    };
    let admission: Admission = serde_json::from_str(&data).map_err(|_| INVALID)?;
    let (is_prewarm, target_ref) = match &admission {
        Admission::Prewarm { prewarm } => (true, prewarm),
        Admission::Immediate(target) => (false, target),
    };
    if let Some(account_id) = resolve_gemini_target(processor, target_ref).await {
        return gemini_session(socket, processor, is_prewarm, account_id).await;
    }
    let Some(mut server) = timeout(
        Duration::from_secs(15),
        admission.connect(socket, |target| open(processor, target)),
    )
    .await
    .map_err(|_| FAILURE)??
    else {
        return Ok(());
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
