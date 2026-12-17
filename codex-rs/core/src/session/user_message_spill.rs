use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use codex_protocol::SessionId;
use codex_protocol::models::ContentItem;
use codex_protocol::user_input::TextElement;
use codex_user_input::ResolvedUserInput;

pub(crate) const LARGE_MESSAGE_THRESHOLD: usize = 256;
pub(crate) const USER_MESSAGES_SUBDIR: &str = "user_messages";
const SELECTION_APPENDIX: &str = "\n\n---\nUser selections:\n";
const MAX_REFERENCE_PATH_BYTES: usize = 4096;

/// Formats a filesystem path as an `@path` reference accepted by native context_sources.
pub(crate) fn format_path_reference(path: &Path) -> String {
    let path = path.to_string_lossy();
    if !path.is_empty()
        && !path.chars().any(char::is_whitespace)
        && !path.chars().any(|ch| {
            matches!(
                ch,
                '\'' | '"' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ';' | ',' | '#'
            )
        })
        && !path
            .as_bytes()
            .last()
            .is_some_and(|byte| matches!(byte, b'.' | b',' | b':' | b'!' | b'?'))
    {
        return format!("@{path}");
    }
    if !path.contains(['\'', '\0', '\r', '\n']) {
        return format!("@'{path}'");
    }
    let quoted = serde_json::to_string(path.as_ref()).unwrap_or_else(|_| format!("{path:?}"));
    format!("@{quoted}")
}

/// Extracts the >256-byte user-authored spill payload without touching the filesystem.
///
/// Any question reply suppresses spilling for the entire message. Selection appendices are folded
/// into the spilled payload only when the user-authored text itself exceeds
/// `LARGE_MESSAGE_THRESHOLD`. Attachment envelopes, contextual fragments, and standalone `@path`
/// references do not count toward the threshold.
pub(super) fn extract_spill_payload(input: &[ResolvedUserInput]) -> Option<String> {
    let mut texts = Vec::new();
    let mut selections = Vec::new();
    for part in input {
        let ResolvedUserInput::Text {
            text,
            text_elements,
        } = part
        else {
            continue;
        };
        if crate::session::context_window_inputs::question_reply_text(text).is_some() {
            return None;
        }
        if text.starts_with("<mekugi-file-attachments-v")
            || crate::context::is_contextual_user_fragment(&ContentItem::InputText {
                text: text.clone(),
            })
        {
            continue;
        }
        if text.starts_with(SELECTION_APPENDIX) {
            selections.push(text.as_str());
            continue;
        }
        if is_standalone_file_reference(text, text_elements) {
            continue;
        }
        texts.push(text.as_str());
    }

    let combined = texts.join("\n");
    if combined.len() <= LARGE_MESSAGE_THRESHOLD {
        return None;
    }

    let mut payload = combined;
    for selection in selections {
        payload.push_str(selection);
    }
    Some(payload)
}

/// Writes an extracted spill payload under `$SESSION_TMP/user_messages/msg-<hex>`.
pub(super) fn write_spill_payload(
    session_id: SessionId,
    codex_home: &Path,
    payload: &str,
) -> Option<PathBuf> {
    if let Err(err) = crate::exec_env::prepare_session_tmp(session_id, codex_home) {
        tracing::warn!(
            %err,
            %session_id,
            "failed to prepare session temp directory for user message spill"
        );
        return None;
    }
    let dir = crate::exec_env::session_tmp_path(session_id).join(USER_MESSAGES_SUBDIR);
    if let Err(err) = crate::exec_env::prepare_private_dir(&dir, codex_home) {
        tracing::warn!(
            %err,
            path = %dir.display(),
            "failed to verify user_messages spill directory"
        );
        return None;
    }
    write_spill_file(&dir, payload)
}

#[cfg(test)]
pub(super) fn maybe_spill_user_message(
    session_id: SessionId,
    codex_home: &Path,
    input: &[ResolvedUserInput],
) -> Option<PathBuf> {
    let payload = extract_spill_payload(input)?;
    write_spill_payload(session_id, codex_home, &payload)
}

fn write_spill_file(dir: &Path, payload: &str) -> Option<PathBuf> {
    for _ in 0..4 {
        let id = uuid::Uuid::new_v4();
        let bytes = &id.as_bytes()[..4];
        let path = dir.join(format!(
            "msg-{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3]
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                tracing::warn!(%err, path = %path.display(), "failed to create user message spill file");
                return None;
            }
        };
        if let Err(err) = file
            .write_all(payload.as_bytes())
            .and_then(|()| file.flush())
        {
            let _ = std::fs::remove_file(&path);
            tracing::warn!(%err, path = %path.display(), "failed to write user message spill file");
            return None;
        }
        return Some(path);
    }
    tracing::warn!(
        dir = %dir.display(),
        "failed to allocate unique user message spill path"
    );
    None
}

fn is_standalone_file_reference(text: &str, text_elements: &[TextElement]) -> bool {
    if !text_elements.is_empty() {
        return false;
    }
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix('@') else {
        return false;
    };
    if rest.is_empty() || rest.len() > MAX_REFERENCE_PATH_BYTES {
        return false;
    }
    if !rest.starts_with(['\'', '"']) && rest.chars().any(char::is_whitespace) {
        return false;
    }
    crate::context_sources::first_invalid_reference(&[trimmed.to_owned()]).is_none()
}

#[cfg(test)]
#[path = "user_message_spill_tests.rs"]
mod tests;
