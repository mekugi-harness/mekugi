//! File-backed receipt storage for the built-in Code Mode MCP server.
//!
//! All event recording and native Codex `ThreadItemPayload` projection lives in
//! `codex_code_mode::receipts` so `code_mode_mcp` and `mekugi-devbox` share
//! one source of truth.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use codex_app_server_protocol::ThreadItemPayload;
use serde_json::Value;

pub(crate) use codex_code_mode::receipts::CodeModeReceipt;
pub(crate) use codex_code_mode::receipts::MAX_RECEIPT_FILE_BYTES;
pub(crate) use codex_code_mode::receipts::ReceiptRecorder;
pub(crate) use codex_code_mode::receipts::receipt_key;
pub(crate) use codex_code_mode::receipts::record_exec_command;
pub(crate) use codex_code_mode::receipts::record_fs_op;
pub(crate) use codex_code_mode::receipts::record_view_image;
pub(crate) use codex_code_mode::receipts::snapshot_before_fs_op;

/// Atomically writes `bytes` to `dir/filename` if the target does not already exist.
fn write_atomic_if_absent(dir: &Path, filename: &str, bytes: &[u8]) -> std::io::Result<()> {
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

pub(crate) fn save_receipt(
    figure_dir: &Path,
    raw_code: &str,
    output_text: &str,
    items: Vec<ThreadItemPayload>,
) -> Result<String, String> {
    if items.is_empty() {
        return Ok(String::new());
    }
    let key = receipt_key(raw_code, output_text);
    let receipt_dir = figure_dir.join("receipts");
    if receipt_dir.join(format!("{key}.json")).exists() {
        return Ok(key);
    }
    let payload = serde_json::to_vec(&CodeModeReceipt { version: 2, items })
        .map_err(|err| format!("serialize receipt failed: {err}"))?;
    if payload.len() as u64 > MAX_RECEIPT_FILE_BYTES {
        return Err("receipt exceeds the delivery limit".into());
    }
    write_atomic_if_absent(&receipt_dir, &format!("{key}.json"), &payload)
        .map_err(|err| format!("write receipt {key} failed: {err}"))?;
    Ok(key)
}

/// Loads and validates a persisted structured execution receipt by `code` and `output_text`.
/// Accepts both v2 native `ThreadItemPayload` receipts and legacy v1 `ops` receipts on disk.
pub(crate) fn load_receipt(figure_dir: &Path, raw_code: &str, output_text: &str) -> Option<String> {
    if raw_code.is_empty() || output_text.is_empty() {
        return None;
    }
    let key = receipt_key(raw_code, output_text);
    let path = figure_dir.join("receipts").join(format!("{key}.json"));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > MAX_RECEIPT_FILE_BYTES {
        return None;
    }
    let raw = fs::read_to_string(&path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    match val.get("version").and_then(Value::as_u64) {
        Some(2) => {
            let parsed: CodeModeReceipt = serde_json::from_value(val).ok()?;
            if parsed.items.is_empty() {
                return None;
            }
            Some(raw)
        }
        Some(1) => {
            let ops = val.get("ops").and_then(Value::as_array)?;
            if ops.is_empty() {
                return None;
            }
            Some(raw)
        }
        _ => None,
    }
}
