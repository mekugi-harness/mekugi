//! Retain Markdown media bytes independently of transcript text and scratch lifetimes.
use std::borrow::Cow;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use axum::response::Response;
use codex_app_server_protocol::ThreadReadParams;
use codex_protocol::SessionId;
use codex_protocol::ThreadId;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::TurnItem;
use codex_utils_image::RetainedImages;
use pulldown_cmark::Event;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::Semaphore;
use tokio::sync::watch;
use tokio::task::JoinSet;
use url::Url;

use super::AttachmentImageBody;
use super::ImageFileRead;
use super::ThreadRequestProcessor;
use super::attachment_unavailable_response;
use super::raster_image_response;
use super::read_workspace_image_file;

type PendingCaptures = HashMap<(ThreadId, [u8; 32]), watch::Receiver<()>>;

/// Register pending captures before announcing an item. A live preview waits
/// for publication, but a replay never starts an outbound request.
pub(crate) struct Captures {
    pending: Mutex<PendingCaptures>,
    slots: Semaphore,
}

impl Default for Captures {
    fn default() -> Self {
        Self {
            pending: Mutex::default(),
            slots: Semaphore::new(4),
        }
    }
}

#[derive(Clone)]
struct Scope {
    store: Arc<RetainedImages>,
    workspace: PathBuf,
    session: SessionId,
}

fn sources(text: &str) -> impl Iterator<Item = String> + '_ {
    Parser::new(text).filter_map(|event| match event {
        Event::Start(Tag::Image { dest_url, .. }) => normalize(&dest_url),
        Event::Start(Tag::Link { dest_url, .. })
            if !is_web(&dest_url)
                && matches!(
                    dest_url.rsplit('.').next()?.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "mp4" | "webm"
                ) =>
        {
            normalize(&dest_url)
        }
        _ => None,
    })
}

fn is_web(source: &str) -> bool {
    source
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        || source
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

fn normalize(source: &str) -> Option<String> {
    if source.is_empty() || source.len() > 32 * 1024 {
        return None;
    }
    if is_web(source) {
        return Some(Url::parse(source).ok()?.to_string());
    }
    if source.starts_with("file:") {
        return Url::parse(source)
            .ok()?
            .to_file_path()
            .ok()?
            .into_os_string()
            .into_string()
            .ok();
    }
    if source.contains("://") || source.starts_with("data:") || source.starts_with("//") {
        return None;
    }
    Some(urlencoding::decode(source).ok()?.into_owned())
}

fn image_key(item: &str, source: &str) -> String {
    if is_web(source) {
        source.to_owned()
    } else {
        format!("{item}\0{source}")
    }
}

impl Captures {
    /// Run under the listener's lifetime, including when there is no browser attached.
    pub(crate) fn capture(
        self: &Arc<Self>,
        jobs: &mut JoinSet<()>,
        item: &TurnItem,
        images: &Arc<RetainedImages>,
        workspace: &Path,
        thread: ThreadId,
        session: SessionId,
    ) {
        if jobs.len() >= 32 {
            return;
        }
        let (id, text) = match item {
            TurnItem::AgentMessage(msg) => {
                let text = match msg.content.as_slice() {
                    [AgentMessageContent::Text { text }] => Cow::Borrowed(text.as_str()),
                    parts => Cow::Owned(
                        parts
                            .iter()
                            .map(|AgentMessageContent::Text { text }| text.as_str())
                            .collect::<String>(),
                    ),
                };
                (&msg.id, text)
            }
            TurnItem::UserMessage(msg) => (&msg.id, Cow::Owned(msg.message())),
            _ => return,
        };
        if !text.contains('[') {
            return;
        }
        let mut sources = sources(&text).take(32 - jobs.len()).peekable();
        if sources.peek().is_none() {
            return;
        }
        let scope = Scope {
            store: Arc::clone(images),
            workspace: workspace.to_owned(),
            session,
        };
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_, rx| rx.has_changed().is_ok());
        for source in sources {
            let key = image_key(id, &source);
            let (done, wait) = watch::channel(());
            let identity = (thread, Sha256::digest(&key).into());
            {
                let mut pending = self
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if pending.contains_key(&identity) {
                    continue;
                }
                pending.insert(identity, wait);
            }
            let captures = Arc::clone(self);
            let scope = scope.clone();
            jobs.spawn(async move {
                if let Ok(_permit) = captures.slots.acquire().await {
                    scope.capture(key, &source).await;
                }
                drop(done);
            });
        }
    }

    #[tracing::instrument(skip_all)]
    async fn wait(&self, thread: ThreadId, key: &str) {
        let receiver = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(thread, Sha256::digest(key).into()))
            .cloned();
        if let Some(mut receiver) = receiver {
            let _ = receiver.changed().await;
        }
    }
}

#[tracing::instrument(skip_all)]
pub(super) async fn preview(
    processor: &ThreadRequestProcessor,
    thread: String,
    request: AttachmentImageBody,
) -> Response {
    let Some(source) = normalize(&request.path) else {
        return attachment_unavailable_response();
    };
    if thread.is_empty() || !request.workspace.is_empty() || request.probe {
        return attachment_unavailable_response();
    }
    let Ok(response) = processor
        .thread_read_response_inner(ThreadReadParams {
            thread_id: thread,
            include_turns: false,
        })
        .await
    else {
        return attachment_unavailable_response();
    };
    let Ok(session) = SessionId::from_string(&response.thread.session_id) else {
        return attachment_unavailable_response();
    };
    let Ok(thread) = ThreadId::from_string(&response.thread.id) else {
        return attachment_unavailable_response();
    };
    let store = if response.thread.ephemeral {
        let Ok(live) = processor.thread_manager.get_thread(thread).await else {
            return attachment_unavailable_response();
        };
        live.thread_extension_data()
            .get_or_init(RetainedImages::ephemeral)
    } else {
        Arc::new(RetainedImages::new(
            processor.config.codex_home.as_path(),
            thread,
        ))
    };
    let scope = Scope {
        store,
        workspace: PathBuf::from(response.thread.cwd.as_str()),
        session,
    };
    let key = image_key(&request.item_id, &source);
    let captures = &processor.thread_state_manager.image_captures;
    captures.wait(thread, &key).await;
    if let Some(bytes) = scope.store.lookup(&key).await {
        return media_response(bytes);
    }
    // Earlier recordings can still reference files on this machine.
    if !is_web(&source)
        && let Ok(_permit) = captures.slots.acquire().await
        && let Some(bytes) = scope.read_local(&source).await
        && let Some((_, bytes)) = scope.store.save(bytes, Some(key)).await
    {
        return media_response(bytes);
    }
    attachment_unavailable_response()
}

fn media_response(bytes: Vec<u8>) -> Response {
    if let Some(mime) = RetainedImages::video_mime(&bytes) {
        return super::binary_response(mime, bytes);
    }
    raster_image_response(bytes)
}

impl Scope {
    #[tracing::instrument(skip_all)]
    async fn read_local(&self, source: &str) -> Option<Vec<u8>> {
        read_workspace_image_file(
            &self.workspace,
            Some(self.session),
            Path::new(source),
            ImageFileRead::Preview,
        )
        .await
        .ok()
    }

    #[tracing::instrument(skip_all)]
    async fn capture(&self, key: String, source: &str) -> Option<()> {
        if self.store.contains(&key).await {
            return Some(());
        }
        let bytes = if is_web(source) {
            tokio::time::timeout(
                Duration::from_secs(12),
                download(Url::parse(source).ok()?, public),
            )
            .await
            .ok()??
        } else {
            self.read_local(source).await?
        };
        self.store.save(bytes, Some(key)).await?;
        Some(())
    }
}

#[cfg(test)]
#[path = "transcript_images_tests.rs"]
mod tests;

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(v6) => {
            matches!(v6.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    v6.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002 | 0x3fff, ..]
                )
        }
    }
}

#[tracing::instrument(skip_all)]
async fn download(mut url: Url, admit: fn(IpAddr) -> bool) -> Option<Vec<u8>> {
    for _ in 0..=4 {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let host = url.host_str()?;
        let port = url.port_or_known_default()?;
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        match url.host()? {
            url::Host::Domain(_) => {
                let addresses: Vec<_> = tokio::net::lookup_host((host, port)).await.ok()?.collect();
                if addresses.is_empty() || !addresses.iter().all(|a| admit(a.ip())) {
                    return None;
                }
                builder = builder.resolve_to_addrs(host, &addresses);
            }
            url::Host::Ipv4(ip) if admit(ip.into()) => {}
            url::Host::Ipv6(ip) if admit(ip.into()) => {}
            _ => return None,
        }
        let mut response = builder.build().ok()?.get(url.clone()).send().await.ok()?;
        if response.status().is_redirection() {
            url = url
                .join(
                    response
                        .headers()
                        .get(reqwest::header::LOCATION)?
                        .to_str()
                        .ok()?,
                )
                .ok()?;
            continue;
        }
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|n| n > RetainedImages::LIMIT as u64)
        {
            return None;
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if data.len() + chunk.len() > RetainedImages::LIMIT {
                return None;
            }
            data.extend_from_slice(&chunk);
        }
        return Some(data);
    }
    None
}
