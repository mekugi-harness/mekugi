//! Audio preparation and duration-based token estimates for model inputs.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use codex_protocol::models::AudioReference;
use codex_protocol::models::ContentItem;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::MAX_PROMPT_AUDIO_INPUT_BYTES;
use codex_protocol::models::ResponseItem;
use codex_utils_cache::BlockingLruCache;
use codex_utils_cache::sha1_digest;
use codex_utils_string::approx_token_count;
use std::io::Cursor;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::OnceLock;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::well_known::FORMAT_ID_WAVE;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use tracing::warn;

mod wav;

pub use wav::wav_duration_seconds;

const AUDIO_PROCESSING_ERROR_PLACEHOLDER: &str =
    "audio content omitted because it could not be processed";
const AUDIO_TOO_LARGE_PLACEHOLDER: &str =
    "audio content omitted because it exceeded the supported size limit; use a smaller audio file";
const UNSUPPORTED_AUDIO_FORMAT_PLACEHOLDER: &str =
    "audio content omitted because its format is not supported; use wav, mp3, m4a, webm, or ogg";

const MAX_PROMPT_AUDIO_BASE64_BYTES: usize = MAX_PROMPT_AUDIO_INPUT_BYTES.div_ceil(3) * 4;
const AUDIO_TOKEN_ESTIMATE_CACHE_SIZE: usize = 32;
const AUDIO_TOKENS_PER_SECOND: u32 = 10;

// A recovered duration is useful for context accounting, but must not
// change which audio survives tool truncation on replay.
#[derive(Clone, Copy)]
struct AudioTokenEstimate {
    context: usize,
    tool: usize,
}

impl AudioTokenEstimate {
    fn fallback(audio_url: &str) -> Self {
        let tool = approx_token_count(audio_url);
        Self {
            context: tool.min(estimate_file_audio_tokens(/*duration*/ None)),
            tool,
        }
    }
}

type AudioTokenCache = BlockingLruCache<[u8; 20], Arc<OnceLock<AudioTokenEstimate>>>;
static AUDIO_TOKEN_ESTIMATE_CACHE: LazyLock<AudioTokenCache> = LazyLock::new(|| {
    BlockingLruCache::new(
        NonZeroUsize::new(AUDIO_TOKEN_ESTIMATE_CACHE_SIZE).unwrap_or(NonZeroUsize::MIN),
    )
});

#[derive(Debug, thiserror::Error)]
pub enum AudioPreparationError {
    #[error("invalid audio data URL: {reason}")]
    InvalidDataUrl { reason: &'static str },
    #[error("unsupported audio format")]
    UnsupportedFormat,
    #[error("audio input is too large ({size} bytes; max {MAX_PROMPT_AUDIO_INPUT_BYTES} bytes)")]
    AudioTooLarge { size: usize },
}

impl AudioPreparationError {
    pub fn placeholder(&self) -> &'static str {
        match self {
            AudioPreparationError::InvalidDataUrl { .. } => AUDIO_PROCESSING_ERROR_PLACEHOLDER,
            AudioPreparationError::UnsupportedFormat => UNSUPPORTED_AUDIO_FORMAT_PLACEHOLDER,
            AudioPreparationError::AudioTooLarge { .. } => AUDIO_TOO_LARGE_PLACEHOLDER,
        }
    }
}

/// Canonicalizes audio inputs and replaces unsupported inputs with text placeholders.
pub fn prepare_response_items(items: &mut [ResponseItem]) {
    for item in items {
        match item {
            ResponseItem::Message { content, .. } => prepare_message_content(content),
            ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } => {
                if let Some(content) = output.content_items_mut() {
                    prepare_tool_output_content(content);
                }
            }
            ResponseItem::AdditionalTools { .. }
            | ResponseItem::Reasoning { .. }
            | ResponseItem::AgentMessage { .. }
            | ResponseItem::LocalShellCall { .. }
            | ResponseItem::FunctionCall { .. }
            | ResponseItem::ToolSearchCall { .. }
            | ResponseItem::CustomToolCall { .. }
            | ResponseItem::ToolSearchOutput { .. }
            | ResponseItem::WebSearchCall { .. }
            | ResponseItem::ImageGenerationCall { .. }
            | ResponseItem::Compaction { .. }
            | ResponseItem::ConfigurationUpdate { .. }
            | ResponseItem::CompactionTrigger { .. }
            | ResponseItem::ContextCompaction { .. }
            | ResponseItem::Other => {}
        }
    }
}

fn prepare_message_content(items: &mut [ContentItem]) {
    for item in items {
        if let ContentItem::InputAudio {
            audio: AudioReference::Inline { audio_url },
        } = item
            && let Err(error) = prepare_audio(audio_url)
        {
            warn!(%error, "failed to prepare message audio");
            *item = ContentItem::InputText {
                text: error.placeholder().to_string(),
            };
        }
    }
}

fn prepare_tool_output_content(items: &mut [FunctionCallOutputContentItem]) {
    for item in items {
        if let FunctionCallOutputContentItem::InputAudio {
            audio: AudioReference::Inline { audio_url },
        } = item
            && let Err(error) = prepare_audio(audio_url)
        {
            warn!(%error, "failed to prepare tool output audio");
            *item = FunctionCallOutputContentItem::InputText {
                text: error.placeholder().to_string(),
            };
        }
    }
}

fn is_data_url(audio_url: &str) -> bool {
    audio_url
        .get(.."data:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
}

/// Normalize one of the audio MIME types admitted by Responses.
pub fn canonical_audio_mime(mime: &str) -> Option<&'static str> {
    if mime.eq_ignore_ascii_case("audio/wav")
        || mime.eq_ignore_ascii_case("audio/x-wav")
        || mime.eq_ignore_ascii_case("audio/wave")
        || mime.eq_ignore_ascii_case("audio/vnd.wave")
    {
        Some("audio/wav")
    } else if mime.eq_ignore_ascii_case("audio/mpeg") || mime.eq_ignore_ascii_case("audio/mp3") {
        Some("audio/mpeg")
    } else if mime.eq_ignore_ascii_case("audio/mp4")
        || mime.eq_ignore_ascii_case("audio/m4a")
        || mime.eq_ignore_ascii_case("audio/x-m4a")
    {
        Some("audio/mp4")
    } else if mime.eq_ignore_ascii_case("audio/webm") {
        Some("audio/webm")
    } else if mime.eq_ignore_ascii_case("audio/ogg") {
        Some("audio/ogg")
    } else {
        None
    }
}

/// Budget one file reference at the inline audio rate. Missing or unusable metadata
/// reserves the full 20 minutes accepted by Responses. Admission belongs to Responses.
pub fn estimate_file_audio_tokens(duration: Option<std::time::Duration>) -> usize {
    const MAX_DURATION: std::time::Duration = std::time::Duration::from_secs(20 * 60);
    let duration = duration
        .filter(|value| !value.is_zero())
        .unwrap_or(MAX_DURATION)
        .min(MAX_DURATION);
    let tokens =
        (duration.as_nanos() * u128::from(AUDIO_TOKENS_PER_SECOND)).div_ceil(1_000_000_000);
    usize::try_from(tokens).unwrap_or(usize::MAX)
}

/// Estimate tool audio on Core's multi-threaded runtime.
pub fn estimate_tool_audio_tokens(audio: &AudioReference) -> usize {
    estimate_tool_audio_tokens_with(audio, |url| cached_estimate(url).tool)
}

/// Code Mode can render on a single thread, where blocking cache access is unavailable.
pub fn estimate_tool_audio_tokens_without_cache(audio: &AudioReference) -> usize {
    estimate_tool_audio_tokens_with(audio, |url| estimate_without_cache(url).tool)
}

fn estimate_tool_audio_tokens_with(
    audio: &AudioReference,
    inline_cost: impl FnOnce(&str) -> usize,
) -> usize {
    match audio {
        AudioReference::Inline { audio_url } => inline_cost(audio_url),
        AudioReference::File { .. } => estimate_file_audio_tokens(/*duration*/ None),
    }
}

/// Estimate inline audio already in history, independently of tool admission.
pub fn estimate_inline_audio_context_tokens(audio_url: &str) -> usize {
    cached_estimate(audio_url).context
}

fn cached_estimate(audio_url: &str) -> AudioTokenEstimate {
    AUDIO_TOKEN_ESTIMATE_CACHE.get_or_init(sha1_digest(audio_url.as_bytes()), || {
        estimate_without_cache(audio_url)
    })
}

fn estimate_without_cache(audio_url: &str) -> AudioTokenEstimate {
    let Ok((mime, bytes)) = decode_audio(audio_url) else {
        return AudioTokenEstimate::fallback(audio_url);
    };
    decoded_audio_estimate(mime, &bytes, audio_url)
}

fn decoded_audio_estimate(mime: &str, bytes: &[u8], audio_url: &str) -> AudioTokenEstimate {
    if let Some(seconds) = audio_duration_seconds(mime, bytes) {
        let tokens = (seconds * f64::from(AUDIO_TOKENS_PER_SECOND)).ceil() as usize;
        return AudioTokenEstimate {
            context: tokens,
            tool: tokens,
        };
    }
    let mut estimate = AudioTokenEstimate::fallback(audio_url);
    if mime == "audio/wav"
        && let Some(tokens) = short_pcm16_riff_tokens(bytes)
    {
        estimate.context = tokens;
    }
    estimate
}

// Some PCM16 writers omit the four-byte WAVE tag from the RIFF length.
// Restrict recovery to a canonical header with internally consistent frame
// metadata and exactly the declared data payload. Never infer missing samples.
fn short_pcm16_riff_tokens(bytes: &[u8]) -> Option<usize> {
    if bytes.len() <= 44
        || &bytes[..4] != b"RIFF"
        || &bytes[8..16] != b"WAVEfmt "
        || &bytes[36..40] != b"data"
    {
        return None;
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let channels = u16_at(22);
    let rate = u32_at(24);
    let stride = u16_at(32);
    let data_len = u32_at(40);
    let size = u32::try_from(bytes.len() - 8).ok()?;
    if u32_at(4) != size - 4
        || u32_at(16) != 16
        || u16_at(20) != 1
        || u16_at(34) != 16
        || channels == 0
        || channels.checked_mul(2) != Some(stride)
        || rate == 0
        || rate.checked_mul(u32::from(stride)) != Some(u32_at(28))
        || data_len != size - 36
        || !data_len.is_multiple_of(u32::from(stride))
    {
        return None;
    }
    let frames = data_len / u32::from(stride);
    let tokens = u64::from(frames) * u64::from(AUDIO_TOKENS_PER_SECOND);
    usize::try_from(tokens.div_ceil(u64::from(rate))).ok()
}

fn audio_duration_seconds(canonical_mime: &str, bytes: &[u8]) -> Option<f64> {
    let media_source: MediaSourceStream<'_> =
        MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    hint.mime_type(canonical_mime);
    let format = match symphonia::default::get_probe().probe(
        &hint,
        media_source,
        FormatOptions::default(),
        MetadataOptions::default(),
    ) {
        Ok(format) => format,
        Err(error) => {
            tracing::trace!(%error, "failed to read audio duration for token estimation");
            return None;
        }
    };
    let track = format.default_track(TrackType::Audio)?;
    let timing = track.time_base.zip(track.duration).or_else(|| {
        format
            .media_info()
            .time_base
            .zip(format.media_info().duration)
    });
    // FFmpeg cannot fill in the lengths when writing a WAV to a pipe.
    if timing.is_none() && format.format_info().format == FORMAT_ID_WAVE {
        return wav::streamed_duration_seconds(bytes);
    }
    let (time_base, duration) = timing?;
    let duration_seconds =
        duration.get() as f64 * f64::from(time_base.numer.get()) / f64::from(time_base.denom.get());
    duration_seconds.is_finite().then_some(duration_seconds)
}

/// Validate the data URL and measure its decoded duration in the same pass.
pub fn prepare_and_measure_inline_audio(
    audio_url: &mut String,
) -> Result<usize, AudioPreparationError> {
    let (mime, bytes) = decode_audio(audio_url)?;
    normalize_validated_header(audio_url, mime);
    Ok(decoded_audio_estimate(mime, &bytes, audio_url).tool)
}

fn prepare_audio(audio_url: &mut String) -> Result<(), AudioPreparationError> {
    let (mime, _) = decode_audio(audio_url)?;
    normalize_validated_header(audio_url, mime);
    Ok(())
}

// The standard base64 decoder has already validated the payload, including padding.
fn normalize_validated_header(url: &mut String, mime: &str) {
    let canonical = format!("data:{mime};base64");
    if let Some((header, _)) = url.split_once(',')
        && header != canonical
    {
        url.replace_range(..header.len(), &canonical);
    }
}

/// Canonical inline representation for a validated payload.
pub fn audio_data_url(mime: &str, data: &[u8]) -> String {
    let mut url =
        String::with_capacity("data:;base64,".len() + mime.len() + data.len().div_ceil(3) * 4);
    url.push_str("data:");
    url.push_str(mime);
    url.push_str(";base64,");
    BASE64_STANDARD.encode_string(data, &mut url);
    url
}

/// Parses a size-bounded audio data URL. A file-writing host also verifies its media container.
pub fn decode_audio(audio_url: &str) -> Result<(&'static str, Vec<u8>), AudioPreparationError> {
    if !is_data_url(audio_url) {
        return Err(AudioPreparationError::InvalidDataUrl {
            reason: "audio input must be a data URL",
        });
    }

    let (metadata, payload) =
        audio_url
            .split_once(',')
            .ok_or(AudioPreparationError::InvalidDataUrl {
                reason: "missing payload separator",
            })?;
    let metadata = metadata
        .get("data:".len()..)
        .ok_or(AudioPreparationError::InvalidDataUrl {
            reason: "missing data URL prefix",
        })?;
    let mut metadata_parts = metadata.split(';');
    let mime = metadata_parts
        .next()
        .filter(|mime| !mime.is_empty())
        .ok_or(AudioPreparationError::InvalidDataUrl {
            reason: "missing media type",
        })?;
    let canonical_mime =
        canonical_audio_mime(mime).ok_or(AudioPreparationError::UnsupportedFormat)?;
    if !metadata_parts.any(|part| part.eq_ignore_ascii_case("base64")) {
        return Err(AudioPreparationError::InvalidDataUrl {
            reason: "audio payload is not base64 encoded",
        });
    }
    if payload.len() > MAX_PROMPT_AUDIO_BASE64_BYTES {
        return Err(AudioPreparationError::AudioTooLarge {
            size: payload.len(),
        });
    }

    let bytes =
        BASE64_STANDARD
            .decode(payload)
            .map_err(|_| AudioPreparationError::InvalidDataUrl {
                reason: "invalid base64 payload",
            })?;
    if bytes.is_empty() {
        return Err(AudioPreparationError::InvalidDataUrl {
            reason: "audio payload is empty",
        });
    }
    if bytes.len() > MAX_PROMPT_AUDIO_INPUT_BYTES {
        return Err(AudioPreparationError::AudioTooLarge { size: bytes.len() });
    }

    Ok((canonical_mime, bytes))
}

#[cfg(test)]
#[path = "audio_preparation_tests.rs"]
mod tests;
