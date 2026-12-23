//! Validated figure storage for the built-in Code Mode MCP server.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use codex_code_mode::MAX_FIGURE_JSON_BYTES;
use serde_json::Value;
use sha2::Digest as _;
use sha2::Sha256;

/// Validated figure receipt returned after persisting an emitted `figure(spec)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SavedFigure {
    pub(crate) id: String,
    pub(crate) title: String,
}

impl SavedFigure {
    pub(crate) fn receipt_line(&self) -> String {
        let label = if self.title.is_empty() {
            "Figure".to_string()
        } else {
            format!("Figure: {}", self.title)
        };
        format!(
            "Figure saved. Embed it in your reply on its own line as [{label}](mekugi:figure/{}).",
            self.id
        )
    }
}

/// Validates a frozen figure payload emitted by `codex-code-mode-host` and
/// atomically stores it in `figure_dir` as `fig_<sha256_prefix>.json`.
///
/// Note: `codex-code-mode-host` already runs input schema validation and emits
/// normalized v1 JSON (which may include computed output fields such as
/// `aggregate`/`counts`), so storage validates the frozen JSON envelope rather
/// than re-running input normalization.
pub(crate) fn save_figure(figure_dir: &Path, raw_json: &str) -> Result<SavedFigure, String> {
    let parsed = parse_frozen_figure(raw_json)?;
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .replace(['[', ']', '\r', '\n'], " ");

    let digest = Sha256::digest(raw_json.as_bytes());
    let mut id = String::with_capacity(20);
    id.push_str("fig_");
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut id, "{byte:02x}");
    }

    write_atomic_if_absent(figure_dir, &format!("{id}.json"), raw_json.as_bytes())
        .map_err(|err| format!("write figure {id} failed: {err}"))?;

    Ok(SavedFigure { id, title })
}

/// Validates a figure ID (`^[A-Za-z0-9_-]{4,64}$`) and loads its JSON payload.
pub(crate) fn load_figure(figure_dir: &Path, id: &str) -> Option<String> {
    if !is_valid_figure_id(id) {
        return None;
    }
    let path = figure_dir.join(format!("{id}.json"));
    let raw = fs::read_to_string(path).ok()?;
    parse_frozen_figure(&raw).ok()?;
    Some(raw)
}

fn parse_frozen_figure(raw_json: &str) -> Result<Value, String> {
    if raw_json.len() > MAX_FIGURE_JSON_BYTES {
        return Err("figure payload exceeds maximum size".to_string());
    }
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|err| format!("invalid figure JSON: {err}"))?;
    let Some(obj) = parsed.as_object() else {
        return Err("figure payload must be a JSON object".to_string());
    };
    if obj.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("figure.version must be 1".to_string());
    }
    if obj
        .get("type")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("figure.type must be a non-empty string".to_string());
    }
    Ok(parsed)
}

/// Atomically writes `bytes` to `dir/filename` if the target does not already exist.
pub(crate) fn write_atomic_if_absent(
    dir: &Path,
    filename: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let dest = dir.join(filename);
    if dest.exists() {
        return Ok(());
    }
    let tmp = dir.join(format!(".{filename}.{}.tmp", uuid::Uuid::now_v7()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

pub(crate) fn is_valid_figure_id(id: &str) -> bool {
    (4..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
