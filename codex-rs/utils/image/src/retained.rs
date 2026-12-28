use std::collections::HashMap;
use std::io::Cursor;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use base64::Engine;
use sha2::Digest;
use sha2::Sha256;

/// Immutable media payloads shared by transcript items within one thread.
#[derive(Clone)]
pub struct RetainedImages(Storage);

#[derive(Clone)]
enum Storage {
    Persistent(PathBuf),
    Ephemeral(Arc<Mutex<MemoryImages>>),
}

#[derive(Default)]
struct MemoryImages {
    refs: HashMap<String, String>,
    blobs: HashMap<String, Vec<u8>>,
    size: usize,
}

impl RetainedImages {
    pub const LIMIT: usize = 32 << 20;

    pub fn new(home: &Path, thread: impl std::fmt::Display) -> Self {
        Self(Storage::Persistent(Self::directory(home, thread)))
    }

    pub fn directory(home: &Path, thread: impl std::fmt::Display) -> PathBuf {
        home.join("session-images")
            .join(Self::digest(&thread.to_string()))
    }

    /// A bounded cache owned by the live thread, never backed by disk.
    pub fn ephemeral() -> Self {
        Self(Storage::Ephemeral(Arc::default()))
    }

    fn digest(key: &str) -> String {
        format!("{:x}", Sha256::digest(key.as_bytes()))
    }

    #[tracing::instrument(skip_all)]
    async fn blob_path(root: &Path, digest: &str) -> Option<PathBuf> {
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let path = root.join(digest);
        let metadata = tokio::fs::symlink_metadata(&path).await.ok()?;
        (metadata.is_file() && metadata.len() <= Self::LIMIT as u64).then_some(path)
    }

    #[tracing::instrument(skip_all)]
    pub async fn read(&self, digest: &str) -> Option<Vec<u8>> {
        match &self.0 {
            Storage::Persistent(root) => tokio::fs::read(Self::blob_path(root, digest).await?)
                .await
                .ok(),
            Storage::Ephemeral(memory) => memory.lock().ok()?.blobs.get(digest).cloned(),
        }
    }

    #[tracing::instrument(skip_all)]
    async fn resolve(&self, key: &str) -> Option<String> {
        let key = Self::digest(key);
        match &self.0 {
            Storage::Persistent(root) => tokio::fs::read_to_string(root.join("refs").join(key))
                .await
                .ok(),
            Storage::Ephemeral(memory) => memory.lock().ok()?.refs.get(&key).cloned(),
        }
    }

    #[tracing::instrument(skip_all)]
    pub async fn contains(&self, key: &str) -> bool {
        let Some(digest) = self.resolve(key).await else {
            return false;
        };
        match &self.0 {
            Storage::Persistent(root) => Self::blob_path(root, &digest).await.is_some(),
            Storage::Ephemeral(_) => true,
        }
    }

    #[tracing::instrument(skip_all)]
    pub async fn lookup(&self, key: &str) -> Option<Vec<u8>> {
        self.read(&self.resolve(key).await?).await
    }

    #[tracing::instrument(skip_all)]
    pub async fn save_data_url(&self, url: &str) -> Option<String> {
        let payload = super::parse_base64_image_data_url(url)?;
        if payload.len() > Self::LIMIT.div_ceil(3) * 4 {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .ok()?;
        self.save(bytes, None).await.map(|(digest, _)| digest)
    }

    /// Recognize video containers only for Markdown. The browser decodes the stream.
    pub fn video_mime(data: &[u8]) -> Option<&'static str> {
        if data.starts_with(b"\x1a\x45\xdf\xa3")
            && data[..data.len().min(512)]
                .windows(7)
                .any(|w| w == b"\x42\x82\x84webm")
        {
            return Some("video/webm");
        }
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        if !(16..=512).contains(&size) || !size.is_multiple_of(4) || data.get(4..8)? != b"ftyp" {
            return None;
        }
        let brands = data.get(8..size)?;
        if brands
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .any(|(index, brand)| index != 1 && brand.starts_with(b"mp4"))
        {
            return Some("video/mp4");
        }
        None
    }

    /// Decode rasters before publishing. Only keyed Markdown media may be video.
    #[tracing::instrument(skip_all)]
    pub async fn save(&self, bytes: Vec<u8>, key: Option<String>) -> Option<(String, Vec<u8>)> {
        if bytes.len() > Self::LIMIT {
            return None;
        }
        let storage = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let digest = format!("{:x}", Sha256::digest(&bytes));
            let video = Self::video_mime(&bytes).is_some();
            if video && key.is_none() {
                return None;
            }
            let stored =
                matches!(&storage, Storage::Persistent(root) if root.join(&digest).is_file());
            if !stored && !video {
                let mut reader = image::ImageReader::new(Cursor::new(&bytes))
                    .with_guessed_format()
                    .ok()?;
                if !matches!(
                    reader.format(),
                    Some(
                        image::ImageFormat::Png
                            | image::ImageFormat::Gif
                            | image::ImageFormat::Jpeg
                            | image::ImageFormat::WebP
                    )
                ) {
                    return None;
                }
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(128 << 20);
                limits.max_image_width = Some(16384);
                limits.max_image_height = Some(16384);
                reader.limits(limits);
                reader.decode().ok()?;
            }
            if !stored && let Storage::Persistent(root) = &storage {
                publish(root, &digest, &bytes).ok()?;
            }
            match storage {
                Storage::Persistent(root) => {
                    if let Some(key) = key {
                        publish(&root.join("refs"), &Self::digest(&key), digest.as_bytes()).ok()?;
                    }
                }
                Storage::Ephemeral(memory) => {
                    let mut images = memory.lock().ok()?;
                    if images.refs.len() >= 256 || images.blobs.len() >= 256 {
                        return None;
                    }
                    if !images.blobs.contains_key(&digest) {
                        if images.size + bytes.len() > Self::LIMIT {
                            return None;
                        }
                        images.size += bytes.len();
                        images.blobs.insert(digest.clone(), bytes.clone());
                    }
                    if let Some(key) = key {
                        images.refs.insert(Self::digest(&key), digest.clone());
                    }
                }
            }
            Some((digest, bytes))
        })
        .await
        .ok()?
    }
}

fn publish(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.persist(dir.join(name))?;
    Ok(())
}
