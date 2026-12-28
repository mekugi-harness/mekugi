//! Structured execution receipts for the built-in Code Mode MCP server.
//!
//! Records actual nested `fs.*`, `exec_command`, `view_image`, and `figure`
//! operations executed inside a Code Mode cell, projects them into native Codex
//! `ThreadItemPayload` values using `codex-shell-command` and
//! `codex-app-server-protocol`, and saves them atomically under
//! `<figure_dir>/receipts/<sha256_prefix>.json`, keyed by
//! `sha256(code + "\\0" + output_text)`.
//! This adds zero tokens to model-visible tool results while letting `acpbridge`
//! and the WebUI reuse the exact native Codex `itemToEntry` projection.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use codex_app_server_protocol::FileUpdateChange;
use codex_app_server_protocol::PatchApplyStatus;
use codex_app_server_protocol::PatchChangeKind;
use codex_app_server_protocol::ThreadItemPayload;
use codex_protocol::items::AgentMessageDelivery;
use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::items::CommandExecutionItem;
use codex_protocol::items::CommandExecutionStatus;
use codex_protocol::items::TurnItem as CoreTurnItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::parse_command::ParsedCommand;
use codex_protocol::protocol::ExecCommandSource;
use codex_shell_command::bash::search_exit_one_is_no_match;
use codex_shell_command::parse_command::parse_command;
use codex_utils_path_uri::LegacyAppPathString;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sha2::Digest as _;
use sha2::Sha256;

use crate::code_mode_mcp::figures::write_atomic_if_absent;

const MAX_DIFF_FILE_BYTES: usize = 512 * 1024;
const MAX_DIFF_OUTPUT_BYTES: usize = 32 * 1024;
const MAX_COMMAND_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_EVENTS_PER_RECEIPT: usize = 256;
const MAX_RECEIPT_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
enum RecordedEvent {
    Message {
        text: String,
        questions: Option<Vec<AsyncUserInputQuestion>>,
    },
    Read {
        path: String,
    },
    Edit {
        path: String,
        kind: PatchChangeKind,
        diff: String,
    },
    Run {
        command: String,
        workdir: Option<String>,
        exit_code: Option<i32>,
        output: Option<String>,
    },
    Image {
        path: String,
    },
    Figure {
        id: String,
        raw_json: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodeModeReceipt {
    pub(crate) version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) items: Vec<ThreadItemPayload>,
}

pub(crate) struct ReceiptRecorder {
    events: Mutex<Vec<RecordedEvent>>,
}

impl ReceiptRecorder {
    pub(crate) fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, event: RecordedEvent) {
        if let Ok(mut guard) = self.events.lock()
            && guard.len() < MAX_EVENTS_PER_RECEIPT
        {
            guard.push(event);
        }
    }

    pub(crate) fn record_message(
        &self,
        text: String,
        questions: Option<Vec<AsyncUserInputQuestion>>,
    ) -> Result<(), String> {
        let mut events = self.events.lock().map_err(|_| "receipt unavailable")?;
        if events.len() >= MAX_EVENTS_PER_RECEIPT {
            return Err("cell receipt full".into());
        }
        events.push(RecordedEvent::Message { text, questions });
        Ok(())
    }

    pub(crate) fn record_figure(&self, id: String, raw_json: String) {
        self.push(RecordedEvent::Figure { id, raw_json });
    }

    /// Projects recorded events into native Codex `ThreadItemPayload` values:
    /// - Suppresses standalone `fs.readFile` calls for paths mutated in the same cell.
    /// - Deduplicates consecutive standalone reads into a single `CommandExecution` item.
    /// - Classifies `exec_command` calls through `codex_shell_command::parse_command`
    ///   and `CommandExecutionPresentation::from_raw`.
    /// - Emits native `FileChange`, `ImageView`, and `FunctionCallOutput` items.
    pub(crate) fn build_items(
        &self,
        cell_workdir: &Path,
        script_error: Option<&str>,
    ) -> Vec<ThreadItemPayload> {
        let events = self
            .events
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default();

        let mut mutated_paths: HashSet<String> = HashSet::new();
        for event in &events {
            if let RecordedEvent::Edit { path, kind, .. } = event {
                mutated_paths.insert(normalize_rel_path(path));
                if let PatchChangeKind::Update {
                    move_path: Some(dest),
                } = kind
                {
                    mutated_paths.insert(normalize_rel_path(&dest.to_string_lossy()));
                }
            }
        }

        let mut items: Vec<ThreadItemPayload> = Vec::with_capacity(events.len() + 1);
        let mut pending_reads: Vec<String> = Vec::new();
        let mut pending_read_norms: HashSet<String> = HashSet::new();

        for event in events {
            match event {
                RecordedEvent::Message { text, questions } => {
                    flush_reads(
                        &mut pending_reads,
                        &mut pending_read_norms,
                        cell_workdir,
                        &mut items,
                    );
                    items.push(ThreadItemPayload::AgentMessage {
                        id: format!("cm-message-{}", items.len()),
                        text,
                        questions,
                        delivery: Some(AgentMessageDelivery::Async),
                        phase: None,
                        moderation: None,
                        memory_citation: None,
                    });
                }
                RecordedEvent::Read { path } => {
                    let norm = normalize_rel_path(&path);
                    if mutated_paths.contains(&norm) {
                        continue;
                    }
                    if pending_read_norms.insert(norm) {
                        pending_reads.push(path);
                    }
                }
                RecordedEvent::Edit { path, kind, diff } => {
                    flush_reads(
                        &mut pending_reads,
                        &mut pending_read_norms,
                        cell_workdir,
                        &mut items,
                    );
                    let idx = items.len();
                    items.push(ThreadItemPayload::FileChange {
                        id: format!("cm-edit-{idx}"),
                        changes: vec![FileUpdateChange { path, kind, diff }],
                        status: PatchApplyStatus::Completed,
                    });
                }
                RecordedEvent::Run {
                    command,
                    workdir,
                    exit_code,
                    output,
                } => {
                    flush_reads(
                        &mut pending_reads,
                        &mut pending_read_norms,
                        cell_workdir,
                        &mut items,
                    );
                    let idx = items.len();
                    let argv = vec!["bash".to_string(), "-lc".to_string(), command.clone()];
                    let parsed_cmd = parse_command(&argv);
                    let resolved_cwd = workdir
                        .as_deref()
                        .map(|w| resolve_op_path(w, cell_workdir))
                        .unwrap_or_else(|| cell_workdir.to_path_buf());
                    let is_no_match = exit_code == Some(1) && search_exit_one_is_no_match(&command);
                    let status = if exit_code.unwrap_or(0) == 0 || is_no_match {
                        CommandExecutionStatus::Completed
                    } else {
                        CommandExecutionStatus::Failed
                    };
                    let item = CoreTurnItem::CommandExecution(CommandExecutionItem {
                        sandbox_type: None,
                        model_context: None,
                        id: format!("cm-cmd-{idx}"),
                        plugin_id: None,
                        script_path: None,
                        process_id: None,
                        command: argv,
                        cwd: path_uri_from_dir(&resolved_cwd),
                        parsed_cmd,
                        source: ExecCommandSource::Agent,
                        interaction_input: None,
                        status,
                        aggregated_output: output,
                        exit_code,
                        duration: None,
                    });
                    items.push(ThreadItemPayload::from(item));
                }
                RecordedEvent::Image { path } => {
                    flush_reads(
                        &mut pending_reads,
                        &mut pending_read_norms,
                        cell_workdir,
                        &mut items,
                    );
                    let idx = items.len();
                    items.push(ThreadItemPayload::ImageView {
                        id: format!("cm-img-{idx}"),
                        path: LegacyAppPathString::from_string(path),
                    });
                }
                RecordedEvent::Figure { id, raw_json } => {
                    flush_reads(
                        &mut pending_reads,
                        &mut pending_read_norms,
                        cell_workdir,
                        &mut items,
                    );
                    items.push(ThreadItemPayload::FunctionCallOutput {
                        id: format!("code-mode-figure:{id}"),
                        name: "figure".to_string(),
                        namespace: Some("functions".to_string()),
                        output: FunctionCallOutputBody::Text(raw_json),
                        source_receipts: Vec::new(),
                    });
                }
            }
        }

        flush_reads(
            &mut pending_reads,
            &mut pending_read_norms,
            cell_workdir,
            &mut items,
        );

        if let Some(err) = script_error.map(str::trim).filter(|s| !s.is_empty()) {
            let idx = items.len();
            items.push(ThreadItemPayload::FunctionCallOutput {
                id: format!("code-mode-error:{idx}"),
                name: "exec".to_string(),
                namespace: Some("functions".to_string()),
                output: FunctionCallOutputBody::Text(truncate_utf8(err, MAX_COMMAND_OUTPUT_BYTES)),
                source_receipts: Vec::new(),
            });
        }

        items
    }
}

fn flush_reads(
    pending_reads: &mut Vec<String>,
    pending_read_norms: &mut HashSet<String>,
    cell_workdir: &Path,
    items: &mut Vec<ThreadItemPayload>,
) {
    if pending_reads.is_empty() {
        return;
    }
    let paths = std::mem::take(pending_reads);
    pending_read_norms.clear();
    let mut command = Vec::with_capacity(1 + paths.len());
    command.push("fs.readFile".to_string());
    command.extend(paths.iter().cloned());
    let parsed_cmd = paths
        .into_iter()
        .map(|path| {
            let name = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.clone());
            ParsedCommand::Read {
                cmd: format!("fs.readFile {path}"),
                name,
                path: PathBuf::from(path),
            }
        })
        .collect();
    let idx = items.len();
    let item = CoreTurnItem::CommandExecution(CommandExecutionItem {
        sandbox_type: None,
        model_context: None,
        id: format!("cm-read-{idx}"),
        plugin_id: None,
        script_path: None,
        process_id: None,
        command,
        cwd: path_uri_from_dir(cell_workdir),
        parsed_cmd,
        source: ExecCommandSource::Agent,
        interaction_input: None,
        status: CommandExecutionStatus::Completed,
        aggregated_output: None,
        exit_code: Some(0),
        duration: None,
    });
    items.push(ThreadItemPayload::from(item));
}

/// Snapshot of pre-edit UTF-8 content taken immediately before `fs.writeFile` or `fs.copyFile`.
pub(crate) struct FsBeforeSnapshot {
    pub(crate) existed: bool,
    pub(crate) text: Option<String>,
}

pub(crate) fn snapshot_before_fs_op(args: &Value, workdir: &Path) -> Option<FsBeforeSnapshot> {
    let op = args.get("op").and_then(Value::as_str)?;
    let raw_path = match op {
        "writeFile" => args.get("path").and_then(Value::as_str)?,
        "copyFile" => args.get("dest").and_then(Value::as_str)?,
        _ => return None,
    };
    if raw_path.is_empty() {
        return None;
    }
    let path = resolve_op_path(raw_path, workdir);
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {
            if op != "writeFile" || meta.len() as usize > MAX_DIFF_FILE_BYTES {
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
                recorder.push(RecordedEvent::Read {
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
            let (kind, diff) = match (before, new_text) {
                (
                    Some(FsBeforeSnapshot {
                        existed,
                        text: Some(old),
                    }),
                    Some(new),
                ) => {
                    let (d, _, _) = build_compact_diff(&old, new);
                    let kind = if existed {
                        PatchChangeKind::Update { move_path: None }
                    } else {
                        PatchChangeKind::Add
                    };
                    (kind, d.unwrap_or_default())
                }
                (Some(FsBeforeSnapshot { existed: false, .. }), _) => {
                    (PatchChangeKind::Add, String::new())
                }
                _ => (PatchChangeKind::Update { move_path: None }, String::new()),
            };
            recorder.push(RecordedEvent::Edit {
                path: path.to_string(),
                kind,
                diff,
            });
        }
        "rename" => {
            if let (Some(old_path), Some(new_path)) = (
                non_empty_str(args, "oldPath"),
                non_empty_str(args, "newPath"),
            ) {
                recorder.push(RecordedEvent::Edit {
                    path: old_path.to_string(),
                    kind: PatchChangeKind::Update {
                        move_path: Some(PathBuf::from(new_path)),
                    },
                    diff: String::new(),
                });
            }
        }
        "copyFile" => {
            if let Some(dest) = non_empty_str(args, "dest") {
                let kind = match before {
                    Some(FsBeforeSnapshot { existed: false, .. }) => PatchChangeKind::Add,
                    _ => PatchChangeKind::Update { move_path: None },
                };
                recorder.push(RecordedEvent::Edit {
                    path: dest.to_string(),
                    kind,
                    diff: String::new(),
                });
            }
        }
        "rm" => {
            if let Some(path) = non_empty_str(args, "path") {
                recorder.push(RecordedEvent::Edit {
                    path: path.to_string(),
                    kind: PatchChangeKind::Delete,
                    diff: String::new(),
                });
            }
        }
        "mkdir" => {
            if let Some(path) = non_empty_str(args, "path") {
                recorder.push(RecordedEvent::Edit {
                    path: path.to_string(),
                    kind: PatchChangeKind::Add,
                    diff: String::new(),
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
    let workdir = non_empty_str(args, "workdir").map(str::to_string);
    recorder.push(RecordedEvent::Run {
        command: command.to_string(),
        workdir,
        exit_code,
        output,
    });
}

pub(crate) fn record_view_image(recorder: &ReceiptRecorder, args: &Value) {
    if let Some(path) = non_empty_str(args, "path") {
        recorder.push(RecordedEvent::Image {
            path: path.to_string(),
        });
    }
}

/// Content-addressed receipt key: first 32 hex chars of `sha256(code + "\\0" + output_text)`.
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

fn normalize_rel_path(path: &str) -> String {
    path.strip_prefix("./").unwrap_or(path).to_string()
}

#[allow(clippy::expect_used)]
fn path_uri_from_dir(dir: &Path) -> PathUri {
    if let Ok(uri) = PathUri::from_host_native_path(dir) {
        return uri;
    }
    PathUri::parse("file:///")
        .unwrap_or_else(|_| PathUri::from_host_native_path(Path::new("/")).expect("root path uri"))
}

fn non_empty_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn resolve_op_path(raw: &str, workdir: &Path) -> PathBuf {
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
    for (marker, lines) in [
        (' ', &old_lines[ctx_start..prefix]),
        ('-', &old_lines[prefix..old_end]),
        ('+', &new_lines[prefix..new_end]),
        (' ', &old_lines[old_end..old_ctx_end]),
    ] {
        for line in lines {
            if out.len() > MAX_DIFF_OUTPUT_BYTES {
                return (
                    Some(truncate_utf8(&out, MAX_DIFF_OUTPUT_BYTES)),
                    added,
                    removed,
                );
            }
            out.push(marker);
            out.push_str(line);
            out.push('\n');
        }
    }
    (Some(out), added, removed)
}
