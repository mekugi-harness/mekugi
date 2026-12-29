//! Keep native audio inline. Stage other uploads as private session files
//! so tools can read them without placing binary data in message text.

use super::Session;
use super::TurnContext;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codex_protocol::models::AudioReference;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelInfo;
use codex_user_input::ResolvedUserInput;
use std::borrow::Cow;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

#[tracing::instrument(skip_all)]
pub(super) async fn prepare<'a>(
    session: &Session,
    turn: &TurnContext,
    model: &ModelInfo,
    input: &'a [ResolvedUserInput],
) -> std::io::Result<Cow<'a, [ResolvedUserInput]>> {
    let mut prepared = Cow::Borrowed(input);
    for (index, item) in input.iter().enumerate() {
        let ResolvedUserInput::File { name, url } = item else {
            continue;
        };
        let session_id = session.session_id();
        let home = turn.config.codex_home.to_path_buf();
        let file_name = name.clone();
        let file_url = Arc::clone(url);
        let audio = model.input_modalities.contains(&InputModality::Audio);
        let result = tokio::task::spawn_blocking(move || {
            crate::exec_env::prepare_session_tmp(session_id, &home)?;
            stage(
                &crate::exec_env::session_tmp_path(session_id),
                &file_name,
                &file_url,
                audio,
            )
        })
        .await
        .map_err(std::io::Error::other)??;
        prepared.to_mut()[index] = match result {
            Staged::Audio(audio) => ResolvedUserInput::Audio {
                audio: Arc::new(audio),
            },
            Staged::File { path, video } => {
                if turn.config.model_provider_id
                    == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID
                {
                    turn.extension_data
                        .get_or_init(crate::gemini::Uploads::default)
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((name.clone(), Arc::clone(url)));
                }
                let note = format!("\n[Attached file: {}]", path.display());
                let client = &session.services.model_client;
                if let Some((extension, bytes)) = video
                    && client.supports_video(model)
                {
                    match client.upload_video(&extension, bytes).await {
                        Ok(file_id) => ResolvedUserInput::Video { note, file_id },
                        Err(_) => ResolvedUserInput::text(format!(
                            "{note} [Native video upload failed; use the file.]"
                        )),
                    }
                } else {
                    ResolvedUserInput::text(note)
                }
            }
        };
    }
    Ok(prepared)
}

enum Staged {
    Audio(AudioReference),
    File {
        path: PathBuf,
        video: Option<(String, Vec<u8>)>,
    },
}

fn stage(dir: &Path, name: &str, url: &str, supports_audio: bool) -> std::io::Result<Staged> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid file upload");
    let (mime, data) = url
        .strip_prefix("data:")
        .and_then(|url| url.split_once(";base64,"))
        .ok_or_else(invalid)?;
    let limit = codex_utils_image::RetainedImages::LIMIT;
    if data.len() > limit.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let path = Path::new(name);
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = mime.split(';').next().unwrap_or_default();
    let video = match mime {
        "video/mp4" => Some("mp4"),
        "video/quicktime" => Some("mov"),
        "video/webm" => Some("webm"),
        "audio/webm" => None,
        _ if matches!(extension.as_str(), "mov" | "mp4" | "m4v" | "webm") => {
            Some(extension.as_str())
        }
        _ => None,
    };
    let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    if supports_audio
        && video.is_none()
        && let Some(audio_mime) = codex_user_input::audio_mime_for_path(path)
            .or_else(|| codex_utils_audio::canonical_audio_mime(mime))
    {
        return Ok(Staged::Audio(AudioReference::Inline {
            audio_url: format!("data:{audio_mime};base64,{data}"),
        }));
    }
    // Client-controlled names are labels, never filesystem paths. Keep only
    // a simple extension for tools that select their decoder by suffix.
    let suffix = if extension.len() <= 16
        && !extension.is_empty()
        && extension.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        format!(".{extension}")
    } else {
        String::new()
    };
    let mut file = tempfile::Builder::new()
        .prefix("attachment-")
        .suffix(&suffix)
        .tempfile_in(dir)?;
    file.write_all(&bytes)?;
    let (_, path) = file.keep()?;
    Ok(Staged::File {
        path,
        video: video.map(|ext| (ext.to_owned(), bytes)),
    })
}
