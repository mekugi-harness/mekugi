//! Structured execution receipts for the built-in Code Mode MCP server.
//!
//! Records actual nested `fs.*`, `exec_command`, `view_image`, and `figure`
//! operations executed inside a Code Mode cell and saves them atomically under
//! `<figure_dir>/receipts/<sha256_prefix>.json`, keyed by `sha256(code + "\0" + output_text)`.
//! This adds zero tokens to model-visible tool results while giving `acpbridge`
//! and the WebUI exact structured diffs, commands, exit codes, and figures.

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;

use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sha2::Digest as _;
use sha2::Sha256;

const MAX_DIFF_FILE_BYTES: usize = 512 * 1024;
const MAX_DIFF_OUTPUT_BYTES: usize = 32 * 1024;
const MAX_COMMAND_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_OPS_PER_RECEIPT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum CodeModeOp {
    Read {
        path: String,
    },
    Edit {
        path: String,
        op: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dest: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
        #[serde(default, skip_serializing_if = "is_zero")]
        added: usize,
        #[serde(default, skip_serializing_if = "is_zero")]
        removed: usize,
    },
    Run {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "exitCode")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    Image {
        path: String,
    },
    Figure {
        id: String,
        title: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CodeModeReceipt {
    pub(crate) version: u32,
    pub(crate) ops: Vec<CodeModeOp>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // required by serde skip_serializing_if
fn is_zero(n: &usize) -> bool {
    *n == 0
}

pub(crate) struct ReceiptRecorder {
    ops: Mutex<Vec<CodeModeOp>>,
}

impl ReceiptRecorder {
    pub(crate) fn new() -> Self {
        Self {
            ops: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn push(&self, op: CodeModeOp) {
        if let Ok(mut guard) = self.ops.lock()
            && guard.len() < MAX_OPS_PER_RECEIPT
        {
            guard.push(op);
        }
    }

    pub(crate) fn take_ops(&self) -> Vec<CodeModeOp> {
        self.ops
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default()
    }
}

/// Snapshot of pre-edit UTF-8 content taken immediately before `fs.writeFile`.
pub(crate) struct FsBeforeSnapshot {
    pub(crate) existed: bool,
    pub(crate) text: Option<String>,
}

pub(crate) fn snapshot_before_fs_op(args: &Value, workdir: &Path) -> Option<FsBeforeSnapshot> {
    if args.get("op").and_then(Value::as_str) != Some("writeFile") {
        return None;
    }
    let raw_path = args.get("path").and_then(Value::as_str)?;
    if raw_path.is_empty() {
        return None;
    }
    let path = resolve_op_path(raw_path, workdir);
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {
            if meta.len() as usize > MAX_DIFF_FILE_BYTES {
                return Some(FsBeforeSnapshot {
                    existed: true,
                    text: None,
                });
            }
            let text = fs::read(&path)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok());
            Some(FsBeforeSnapshot {
                existed: true,
                text,
            })
        }
        Ok(_) => Some(FsBeforeSnapshot {
            existed: true,
            text: None,
        }),
        Err(_) => Some(FsBeforeSnapshot {
            existed: false,
            text: Some(String::new()),
        }),
    }
}

pub(crate) fn record_fs_op(
    recorder: &ReceiptRecorder,
    args: &Value,
    result: &Value,
    before: Option<FsBeforeSnapshot>,
) {
    if result.get("error").is_some() {
        return;
    }
    let Some(op) = args.get("op").and_then(Value::as_str) else {
        return;
    };
    match op {
        "readFile" => {
            if let Some(path) = non_empty_str(args, "path") {
                recorder.push(CodeModeOp::Read {
                    path: path.to_string(),
                });
            }
        }
        "writeFile" => {
            let Some(path) = non_empty_str(args, "path") else {
                return;
            };
            let encoding = args.get("encoding").and_then(Value::as_str);
            let new_text = match encoding {
                Some("utf8") | None => args
                    .get("data")
                    .and_then(Value::as_str)
                    .filter(|s| s.len() <= MAX_DIFF_FILE_BYTES),
                _ => None,
            };
            let (op_kind, diff, added, removed) = match (before, new_text) {
                (
                    Some(FsBeforeSnapshot {
                        existed,
                        text: Some(old),
                    }),
                    Some(new),
                ) => {
                    let (d, a, r) = build_compact_diff(&old, new);
                    let kind = if existed { "update" } else { "add" };
                    (kind.to_string(), d, a, r)
                }
                (Some(FsBeforeSnapshot { existed: false, .. }), _) => {
                    ("add".to_string(), None, 0, 0)
                }
                _ => ("update".to_string(), None, 0, 0),
            };
            recorder.push(CodeModeOp::Edit {
                path: path.to_string(),
                op: op_kind,
                dest: None,
                diff,
                added,
                removed,
            });
        }
        "rename" => {
            if let (Some(old_path), Some(new_path)) = (
                non_empty_str(args, "oldPath"),
                non_empty_str(args, "newPath"),
            ) {
                recorder.push(CodeModeOp::Edit {
                    path: old_path.to_string(),
                    op: "rename".to_string(),
                    dest: Some(new_path.to_string()),
                    diff: None,
                    added: 0,
                    removed: 0,
                });
            }
        }
        "copyFile" => {
            if let (Some(src), Some(dest)) =
                (non_empty_str(args, "src"), non_empty_str(args, "dest"))
            {
                recorder.push(CodeModeOp::Edit {
                    path: src.to_string(),
                    op: "copy".to_string(),
                    dest: Some(dest.to_string()),
                    diff: None,
                    added: 0,
                    removed: 0,
                });
            }
        }
        "rm" => {
            if let Some(path) = non_empty_str(args, "path") {
                recorder.push(CodeModeOp::Edit {
                    path: path.to_string(),
                    op: "delete".to_string(),
                    dest: None,
                    diff: None,
                    added: 0,
                    removed: 0,
                });
            }
        }
        "mkdir" => {
            if let Some(path) = non_empty_str(args, "path") {
                recorder.push(CodeModeOp::Edit {
                    path: path.to_string(),
                    op: "mkdir".to_string(),
                    dest: None,
                    diff: None,
                    added: 0,
                    removed: 0,
                });
            }
        }
        _ => {}
    }
}

pub(crate) fn record_exec_command(recorder: &ReceiptRecorder, args: &Value, result: &Value) {
    let Some(command) = non_empty_str(args, "cmd") else {
        return;
    };
    let exit_code = result
        .get("exit_code")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok());
    let output = result
        .get("output")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8(s, MAX_COMMAND_OUTPUT_BYTES));
    recorder.push(CodeModeOp::Run {
        command: command.to_string(),
        exit_code,
        output,
    });
}

pub(crate) fn record_view_image(recorder: &ReceiptRecorder, args: &Value) {
    if let Some(path) = non_empty_str(args, "path") {
        recorder.push(CodeModeOp::Image {
            path: path.to_string(),
        });
    }
}

/// Content-addressed receipt key: first 32 hex chars of `sha256(code + "\0" + output_text)`.
pub(crate) fn receipt_key(raw_code: &str, output_text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_code.as_bytes());
    hasher.update([0_u8]);
    hasher.update(output_text.as_bytes());
    let digest = hasher.finalize();
    let mut key = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut key, "{byte:02x}");
    }
    key
}

pub(crate) fn save_receipt(
    figure_dir: &Path,
    raw_code: &str,
    output_text: &str,
    ops: Vec<CodeModeOp>,
) -> Result<String, String> {
    if ops.is_empty() {
        return Ok(String::new());
    }
    let key = receipt_key(raw_code, output_text);
    let receipt_dir = figure_dir.join("receipts");
    fs::create_dir_all(&receipt_dir).map_err(|err| format!("create receipt dir failed: {err}"))?;
    let dest = receipt_dir.join(format!("{key}.json"));
    if dest.exists() {
        return Ok(key);
    }
    let payload = serde_json::to_vec(&CodeModeReceipt { version: 1, ops })
        .map_err(|err| format!("serialize receipt failed: {err}"))?;
    let tmp = receipt_dir.join(format!(".{key}.{}.tmp", uuid::Uuid::now_v7()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write receipt {key} failed: {err}"));
    }
    Ok(key)
}

fn non_empty_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn resolve_op_path(raw: &str, workdir: &Path) -> std::path::PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        workdir.join(p)
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 3);
    out.push_str(&s[..end]);
    out.push('…');
    out
}

/// Computes a compact unified hunk around the changed line span between `old` and `new`.
fn build_compact_diff(old: &str, new: &str) -> (Option<String>, usize, usize) {
    if old == new {
        return (None, 0, 0);
    }
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    let mut prefix = 0;
    let min_len = old_lines.len().min(new_lines.len());
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut old_end = old_lines.len();
    let mut new_end = new_lines.len();
    while old_end > prefix && new_end > prefix && old_lines[old_end - 1] == new_lines[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }

    let removed = old_end - prefix;
    let added = new_end - prefix;
    if removed == 0 && added == 0 {
        return (None, 0, 0);
    }

    const CONTEXT: usize = 3;
    let ctx_start = prefix.saturating_sub(CONTEXT);
    let old_ctx_end = (old_end + CONTEXT).min(old_lines.len());
    let new_ctx_end = (new_end + CONTEXT).min(new_lines.len());

    let old_start_1 = if old_lines.is_empty() {
        0
    } else {
        ctx_start + 1
    };
    let new_start_1 = if new_lines.is_empty() {
        0
    } else {
        ctx_start + 1
    };
    let old_count = old_ctx_end - ctx_start;
    let new_count = new_ctx_end - ctx_start;

    let mut out = format!("@@ -{old_start_1},{old_count} +{new_start_1},{new_count} @@\n");
    for line in &old_lines[ctx_start..prefix] {
        if out.len() > MAX_DIFF_OUTPUT_BYTES {
            return (
                Some(truncate_utf8(&out, MAX_DIFF_OUTPUT_BYTES)),
                added,
                removed,
            );
        }
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_end] {
        if out.len() > MAX_DIFF_OUTPUT_BYTES {
            return (
                Some(truncate_utf8(&out, MAX_DIFF_OUTPUT_BYTES)),
                added,
                removed,
            );
        }
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_end] {
        if out.len() > MAX_DIFF_OUTPUT_BYTES {
            return (
                Some(truncate_utf8(&out, MAX_DIFF_OUTPUT_BYTES)),
                added,
                removed,
            );
        }
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_end..old_ctx_end] {
        if out.len() > MAX_DIFF_OUTPUT_BYTES {
            return (
                Some(truncate_utf8(&out, MAX_DIFF_OUTPUT_BYTES)),
                added,
                removed,
            );
        }
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    (Some(out), added, removed)
}
