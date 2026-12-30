//! Shared byte/token truncation for tool and exec output.

mod text_labels;
pub use text_labels::TextLabels;

use std::borrow::Cow;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use codex_protocol::mcp::CallToolResult;
use codex_protocol::mcp::plain_output_text;
use codex_protocol::models::AudioReference;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_utils_string::TextTruncation;
pub use codex_utils_string::approx_bytes_for_tokens;
pub use codex_utils_string::approx_token_count;
pub use codex_utils_string::approx_tokens_from_byte_count;
use codex_utils_string::plan_byte_truncation;
use codex_utils_string::plan_token_truncation;

pub use codex_protocol::protocol::TruncationPolicy;

/// Subdirectory inside `$SESSION_TMP` where truncated output portions are saved.
pub const TRUNCATED_OUTPUT_SUBDIR: &str = "truncated_output";

/// Default per-session byte cap for spilled truncated output files (64 MiB).
pub const DEFAULT_SPILL_DIR_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Returns the truncated-output directory under a session's `$SESSION_TMP`.
pub fn truncated_output_dir(session_tmp: &Path) -> PathBuf {
    session_tmp.join(TRUNCATED_OUTPUT_SUBDIR)
}

/// Removes `$SESSION_TMP/truncated_output` if it exists as a regular directory,
/// refusing to follow symlinks on either `session_tmp` or the subdirectory.
pub fn prune_truncated_output_dir(session_tmp: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(session_tmp) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    }
    let spill_dir = truncated_output_dir(session_tmp);
    match std::fs::symlink_metadata(&spill_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    }
    match std::fs::remove_dir_all(&spill_dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Writes `omitted` to a newly created file `<dir>/<id>`, creating `dir` on demand,
/// evicts oldest existing spill files beyond [`DEFAULT_SPILL_DIR_MAX_BYTES`], and
/// returns the short unique `id`.
pub fn spill_truncated_output(dir: &Path, omitted: &str) -> std::io::Result<String> {
    spill_truncated_output_with_cap(dir, omitted, DEFAULT_SPILL_DIR_MAX_BYTES)
}

/// Writes `omitted` to a newly created file `<dir>/<id>`, creating `dir` on demand,
/// evicts the oldest existing regular files in `dir` until total size is at most
/// `max_bytes` (always keeping the newly written file), and returns the short unique `id`.
pub fn spill_truncated_output_with_cap(
    dir: &Path,
    omitted: &str,
    max_bytes: u64,
) -> std::io::Result<String> {
    static COUNTER: AtomicU64 = AtomicU64::new(1);

    if let Some(parent) = dir.parent() {
        reject_non_dir_if_present(parent)?;
    }
    reject_non_dir_if_present(dir)?;

    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    ensure_regular_dir(dir)?;

    let pid = u64::from(std::process::id());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);

    for _ in 0..16 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Mix pid, timestamp, and monotonic counter into an 8-hex-char ID.
        let mixed = nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ pid.wrapping_mul(0xBF58_476D_1CE4_E5B9)
            ^ seq.wrapping_mul(0x94D0_49BB_1331_11EB);
        let id = format!("{:08x}", (mixed ^ (mixed >> 32)) as u32);
        let path = dir.join(&id);

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(omitted.as_bytes())?;
                drop(file);
                evict_oldest_spills(dir, OsStr::new(&id), max_bytes);
                return Ok(id);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique truncated output id",
    ))
}

struct SpillEntry {
    path: PathBuf,
    file_name: OsString,
    len: u64,
    modified: SystemTime,
}

fn reject_non_dir_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "truncated output path is not a regular directory: {}",
                path.display()
            ),
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn ensure_regular_dir(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "truncated output path is not a regular directory: {}",
                path.display()
            ),
        ))
    }
}

fn is_spill_id_name(name: &OsStr) -> bool {
    name.to_str().is_some_and(|s| {
        s.len() == 8
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn evict_oldest_spills(dir: &Path, keep_file_name: &OsStr, max_bytes: u64) {
    if !std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut total_bytes: u64 = 0;
    let mut evictable = Vec::new();

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        if !is_spill_id_name(file_name.as_os_str()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        total_bytes = total_bytes.saturating_add(len);
        if file_name.as_os_str() != keep_file_name {
            evictable.push(SpillEntry {
                path,
                file_name,
                len,
                modified: meta.modified().unwrap_or(UNIX_EPOCH),
            });
        }
    }

    if total_bytes <= max_bytes {
        return;
    }

    evictable.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });

    for entry in evictable {
        if total_bytes <= max_bytes {
            break;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => total_bytes = total_bytes.saturating_sub(entry.len),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                total_bytes = total_bytes.saturating_sub(entry.len);
            }
            Err(_) => {}
        }
    }
}

fn annotate_marker_with_spill(content: &str, edit: &mut TextTruncation, spill_dir: Option<&Path>) {
    let Some(dir) = spill_dir else {
        return;
    };
    if edit.removed.is_empty() {
        return;
    }
    let omitted = &content[edit.removed.start..edit.removed.end];
    let Ok(id) = spill_truncated_output(dir, omitted) else {
        return;
    };
    if let Some(prefix) = edit.marker.strip_suffix('…') {
        edit.marker = format!("{prefix} (id: {id})…");
    } else {
        edit.marker.push_str(&format!(" (id: {id})"));
    }
}

/// Adds the existing 20% allowance for serialization and headers.
/// Saved history budgets already include this allowance.
pub fn with_serialization_allowance(policy: TruncationPolicy) -> TruncationPolicy {
    policy * 1.2
}

pub fn formatted_truncate_text(content: &str, policy: TruncationPolicy) -> String {
    formatted_truncate_text_with_spill(content, policy, /*spill_dir*/ None)
}

pub fn formatted_truncate_text_with_spill(
    content: &str,
    policy: TruncationPolicy,
    spill_dir: Option<&Path>,
) -> String {
    if content.len() <= policy.byte_budget() {
        return content.to_string();
    }

    let (counts, body) = match split_warning(content) {
        Some((_, body)) if fits_with_marker(body, policy.byte_budget()) => {
            return content.to_owned();
        }
        Some(warning) => warning,
        None => (OutputCounts::default(), content),
    };
    format_truncated_text(body, policy, &mut [], spill_dir, counts)
}

#[derive(Default)]
struct OutputCounts {
    tokens: usize,
    lines: usize,
}

fn split_warning(text: &str) -> Option<(OutputCounts, &str)> {
    let rest = text.strip_prefix("Warning: truncated output (original token count: ")?;
    let (tokens, rest) = rest.split_once(")\n")?;
    let tokens = tokens.parse().ok()?;
    let (lines, body) = if let Some(rest) = rest.strip_prefix("Total output lines: ") {
        let (lines, body) = rest.split_once("\n\n")?;
        (lines.parse().ok()?, body)
    } else if let Some(body) = rest.strip_prefix('\n') {
        (0, body)
    } else {
        // CapturedStream can report collection loss instead of a line count.
        // Keep that notice in the body when replacing the warning.
        let (notice, _) = rest
            .strip_prefix("... ")?
            .split_once(" bytes omitted ...\n\n")?;
        notice.parse::<usize>().ok()?;
        (0, rest)
    };
    Some((OutputCounts { tokens, lines }, body))
}

// A nested marker is outside the retained-text budget. If both retained
// ends still fit, keep the original spill ID instead of spilling the marker.
fn fits_with_marker(body: &str, budget: usize) -> bool {
    // Even a 20-digit count and a spill ID fit in 64 bytes.
    const MAX_MARKER_BYTES: usize = 64;
    if body.len().saturating_sub(budget) > MAX_MARKER_BYTES {
        return false;
    }
    let (left, right) = body.split_at(body.floor_char_boundary(body.len() / 2));
    let Some((head, _)) = left.rsplit_once('…') else {
        return false;
    };
    let Some((_, tail)) = right.split_once('…') else {
        return false;
    };
    let marker = &body[head.len()..body.len() - tail.len()];
    head.len() + tail.len() <= budget
        && marker.len() <= MAX_MARKER_BYTES
        && (marker.contains(" tokens truncated") || marker.contains(" chars truncated"))
}

fn try_truncate_json_envelope(
    content: &str,
    policy: TruncationPolicy,
    spill_dir: Option<&Path>,
    counts: &mut OutputCounts,
) -> Option<String> {
    let trimmed = content.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let mut map =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed).ok()?;
    let (key, field) = map
        .iter_mut()
        .filter_map(|(key, value)| match value {
            serde_json::Value::String(field) => Some((key, field)),
            _ => None,
        })
        .max_by_key(|(_, field)| field.len())?;
    let key = key.clone();
    let raw = std::mem::take(field);
    let overhead = serde_json::to_string(&map).ok()?.len();
    let available = policy.byte_budget().checked_sub(overhead)?;
    let (inner, body) = split_warning(&raw).unwrap_or((OutputCounts::default(), &raw));
    counts.tokens = counts.tokens.max(inner.tokens);
    counts.lines = counts.lines.max(inner.lines);

    // Only the field changes. Size its escaped representation without repeatedly
    // serializing the rest of the object or writing speculative spill files.
    let mut budget = available;
    let field = loop {
        let field_policy = match policy {
            TruncationPolicy::Bytes(_) => TruncationPolicy::Bytes(budget),
            TruncationPolicy::Tokens(_) => {
                TruncationPolicy::Tokens(budget / approx_bytes_for_tokens(1))
            }
        };
        let candidate = truncate_text(body, field_policy);
        let escaped = serde_json::to_string(&candidate).ok()?.len() - 2;
        let reserve = if spill_dir.is_some() && body.len() > field_policy.byte_budget() {
            " (id: 00000000)".len()
        } else {
            0
        };
        let size = escaped + reserve;
        if size <= available || budget == 0 {
            break if reserve == 0 {
                candidate
            } else {
                truncate_text_with_spill(body, field_policy, spill_dir)
            };
        }
        budget = budget.saturating_mul(available) / size;
    };
    map.insert(key, serde_json::Value::String(field));
    serde_json::to_string(&map).ok()
}

fn format_truncated_text(
    body: &str,
    policy: TruncationPolicy,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
    mut counts: OutputCounts,
) -> String {
    let (snippet, edit) = if boundaries.is_empty()
        && let Some(json) = try_truncate_json_envelope(body, policy, spill_dir, &mut counts)
    {
        (json, None)
    } else {
        truncate_text_with_plan(body, policy, spill_dir)
    };
    let tokens = counts.tokens.max(approx_token_count(body));
    let lines = counts.lines.max(body.lines().count());
    let header = format!(
        "Warning: truncated output (original token count: {tokens})\nTotal output lines: {lines}\n\n"
    );
    for boundary in boundaries {
        boundary.text_offset = match &edit {
            Some(edit) => rendered_offset(edit, boundary.text_offset, header.len()),
            None => header.len() + boundary.text_offset,
        };
    }
    header + &snippet
}

pub fn truncate_text(content: &str, policy: TruncationPolicy) -> String {
    truncate_text_with_spill(content, policy, /*spill_dir*/ None)
}

pub fn truncate_text_with_spill(
    content: &str,
    policy: TruncationPolicy,
    spill_dir: Option<&Path>,
) -> String {
    truncate_text_with_plan(content, policy, spill_dir).0
}

// Only token-budget callers supply boundaries that need remapping.
fn truncate_text_with_plan(
    content: &str,
    policy: TruncationPolicy,
    spill_dir: Option<&Path>,
) -> (String, Option<TextTruncation>) {
    match policy {
        TruncationPolicy::Bytes(bytes) => match plan_byte_truncation(content, bytes) {
            Some(mut edit) => {
                annotate_marker_with_spill(content, &mut edit, spill_dir);
                (edit.apply(content), None)
            }
            None => (content.to_owned(), None),
        },
        TruncationPolicy::Tokens(tokens) => match plan_token_truncation(content, tokens) {
            Some(mut edit) => {
                annotate_marker_with_spill(content, &mut edit, spill_dir);
                (edit.apply(content), Some(edit))
            }
            None => (content.to_owned(), None),
        },
    }
}

/// Replaces an oversized serialized MCP result with a bounded text preview while preserving its
/// error status and supported bounded metadata.
pub fn truncate_mcp_tool_result(
    result: &CallToolResult,
    max_bytes: usize,
) -> Cow<'_, CallToolResult> {
    let Ok(mut serialized) = serde_json::to_string(result) else {
        return Cow::Borrowed(result);
    };
    if serialized.len() <= max_bytes {
        return Cow::Borrowed(result);
    }
    // Once metadata becomes preview text, history writers can no longer
    // identify the authentication challenge by its key.
    if let Cow::Owned(redacted) = result.without_auth_challenge() {
        serialized = serde_json::to_string(&redacted).unwrap_or_default();
    }

    let meta = None;

    // Keep plain output recognizable after truncation. Rich results retain their
    // serialized preview so history can distinguish them from plain output.
    if result.is_error != Some(true)
        && result.structured_content.is_none()
        && result.meta.is_none()
        && let Some(blocks) = result
            .content
            .iter()
            .map(plain_output_text)
            .collect::<Option<Vec<_>>>()
        && blocks.iter().any(|text| !text.is_empty())
    {
        serialized.clear();
        serialized.push_str("Truncated tool output:");
        for text in blocks {
            serialized.push('\n');
            serialized.push_str(text);
        }
    }

    let mut preview_budget = max_bytes;
    loop {
        let preview = if preview_budget == 0 {
            String::new()
        } else {
            truncate_text(&serialized, TruncationPolicy::Bytes(preview_budget))
        };
        let truncated = CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": preview,
            })],
            structured_content: None,
            is_error: result.is_error,
            meta: meta.clone(),
        };
        let Ok(truncated_serialized) = serde_json::to_string(&truncated) else {
            return Cow::Borrowed(result);
        };
        let truncated_len = truncated_serialized.len();
        if truncated_len <= max_bytes || preview_budget == 0 {
            return Cow::Owned(truncated);
        }

        // The preview is serialized as a JSON string, so escaping can make it exceed its raw byte
        // budget. Scale the next budget by the observed size of the complete replacement.
        preview_budget = (preview_budget.saturating_mul(max_bytes) / truncated_len)
            .min(preview_budget.saturating_sub(1));
    }
}

/// Applies the existing byte/token budget without changing success metadata or media ordering.
pub fn truncate_function_output_payload(
    output: &mut FunctionCallOutputPayload,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
) {
    truncate_function_output_payload_with_spill(
        output,
        policy,
        estimate_audio_token_count,
        /*spill_dir*/ None,
    );
}

/// Applies the existing byte/token budget and optionally spills omitted text to `spill_dir`.
pub fn truncate_function_output_payload_with_spill(
    output: &mut FunctionCallOutputPayload,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    spill_dir: Option<&Path>,
) {
    match &mut output.body {
        FunctionCallOutputBody::Text(text) => {
            *text = truncate_text_with_spill(text, policy, spill_dir);
        }
        FunctionCallOutputBody::ContentItems(items) => {
            *items = truncate_output_items(
                Cow::Borrowed(items),
                policy,
                estimate_audio_token_count,
                &mut [],
                spill_dir,
            );
        }
    }
}

/// An uncharged boundary in the original logical output. Token-boundary
/// formatters update the item index and UTF-8 text offset to the rendered
/// position, including when content at that position was omitted.
///
/// At entry, item indices are clamped to the end of the input, text offsets
/// round down to an in-bounds UTF-8 boundary, and offsets on non-text items
/// are zeroed. Positions preceding an earlier boundary move to that position,
/// preserving caller order. On return, boundaries refer to the rendered items;
/// an end boundary precedes any generated omission notices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputBoundary {
    pub item_index: usize,
    pub text_offset: usize,
}

/// Format text-only output as a whole observation, including the truncation
/// warning. Charge mixed text and audio against the budget in order while
/// preserving images.
pub fn formatted_truncate_function_output_items_with_policy<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
) -> Vec<FunctionCallOutputContentItem> {
    formatted_output(
        items.into(),
        policy,
        estimate_audio_token_count,
        &mut [],
        /*spill_dir*/ None,
    )
}

pub fn formatted_truncate_function_output_items_with_spill<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    spill_dir: Option<&Path>,
) -> Vec<FunctionCallOutputContentItem> {
    formatted_output(
        items.into(),
        policy,
        estimate_audio_token_count,
        &mut [],
        spill_dir,
    )
}

/// As above, with zero-width boundaries for callers that have already dropped
/// output. Input positions are normalized as documented on [`OutputBoundary`].
pub fn formatted_output_at_token_boundaries<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    max_tokens: usize,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
) -> Vec<FunctionCallOutputContentItem> {
    formatted_output_at_token_boundaries_with_spill(
        items,
        max_tokens,
        estimate_audio_token_count,
        boundaries,
        /*spill_dir*/ None,
    )
}

pub fn formatted_output_at_token_boundaries_with_spill<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    max_tokens: usize,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
) -> Vec<FunctionCallOutputContentItem> {
    let items = items.into();
    normalize_boundaries(&items, boundaries);
    formatted_output(
        items,
        TruncationPolicy::Tokens(max_tokens),
        estimate_audio_token_count,
        boundaries,
        spill_dir,
    )
}

fn formatted_output(
    items: Cow<'_, [FunctionCallOutputContentItem]>,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
) -> Vec<FunctionCallOutputContentItem> {
    let mut combined_len = 0;
    for item in items.iter() {
        let FunctionCallOutputContentItem::InputText { text } = item else {
            return truncate_output_items(
                items,
                policy,
                estimate_audio_token_count,
                boundaries,
                spill_dir,
            );
        };
        combined_len += usize::from(combined_len != 0) + text.len();
    }
    if combined_len <= policy.byte_budget() {
        return items.into_owned();
    }

    if boundaries.is_empty()
        && let [FunctionCallOutputContentItem::InputText { text }] = items.as_ref()
    {
        return vec![FunctionCallOutputContentItem::InputText {
            text: formatted_truncate_text_with_spill(text, policy, spill_dir),
        }];
    }

    let mut combined = String::with_capacity(combined_len);
    let mut next_boundary = 0;
    let mut counts = OutputCounts::default();
    for (index, item) in items.iter().enumerate() {
        if let FunctionCallOutputContentItem::InputText { text } = item {
            if !combined.is_empty() {
                combined.push('\n');
            }
            let (inner, body) = split_warning(text).unwrap_or((OutputCounts::default(), text));
            counts.tokens = counts
                .tokens
                .saturating_add(inner.tokens.max(approx_token_count(body)));
            counts.lines = counts
                .lines
                .saturating_add(inner.lines.max(body.lines().count()));
            let stripped_prefix_len = text.len() - body.len();
            while let Some(boundary) = boundaries.get_mut(next_boundary)
                && boundary.item_index == index
            {
                boundary.item_index = 0;
                boundary.text_offset =
                    combined.len() + boundary.text_offset.saturating_sub(stripped_prefix_len);
                next_boundary += 1;
            }
            combined.push_str(body);
        }
    }
    // A boundary after the last item belongs at the end of the merged text.
    for boundary in &mut boundaries[next_boundary..] {
        boundary.item_index = 0;
        boundary.text_offset = combined.len();
    }
    vec![FunctionCallOutputContentItem::InputText {
        text: format_truncated_text(&combined, policy, boundaries, spill_dir, counts),
    }]
}

pub fn truncate_function_output_items_with_policy(
    items: &[FunctionCallOutputContentItem],
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
) -> Vec<FunctionCallOutputContentItem> {
    truncate_output_items(
        Cow::Borrowed(items),
        policy,
        estimate_audio_token_count,
        &mut [],
        /*spill_dir*/ None,
    )
}

/// Budget in input order even if a caller previously dropped every media item.
/// Input positions are normalized as documented on [`OutputBoundary`].
pub fn mixed_output_at_token_boundaries<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    max_tokens: usize,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
) -> Vec<FunctionCallOutputContentItem> {
    mixed_output_at_token_boundaries_with_spill(
        items,
        max_tokens,
        estimate_audio_token_count,
        boundaries,
        /*spill_dir*/ None,
    )
}

pub fn mixed_output_at_token_boundaries_with_spill<'a>(
    items: impl Into<Cow<'a, [FunctionCallOutputContentItem]>>,
    max_tokens: usize,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
) -> Vec<FunctionCallOutputContentItem> {
    let items = items.into();
    normalize_boundaries(&items, boundaries);
    truncate_output_items(
        items,
        TruncationPolicy::Tokens(max_tokens),
        estimate_audio_token_count,
        boundaries,
        spill_dir,
    )
}

fn normalize_boundaries(
    items: &[FunctionCallOutputContentItem],
    boundaries: &mut [OutputBoundary],
) {
    let mut previous = (0, 0);
    for boundary in boundaries {
        let item_index = boundary.item_index.min(items.len());
        let text_offset = match items.get(item_index) {
            Some(FunctionCallOutputContentItem::InputText { text }) => {
                text.floor_char_boundary(boundary.text_offset.min(text.len()))
            }
            _ => 0,
        };
        previous = previous.max((item_index, text_offset));
        (boundary.item_index, boundary.text_offset) = previous;
    }
}

fn truncate_output_items(
    items: Cow<'_, [FunctionCallOutputContentItem]>,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
) -> Vec<FunctionCallOutputContentItem> {
    match items {
        Cow::Borrowed(items) => truncate_output_iter(
            items.iter().map(Cow::Borrowed),
            policy,
            estimate_audio_token_count,
            boundaries,
            spill_dir,
            &mut FigureReceipts::default(),
        ),
        Cow::Owned(items) => truncate_output_iter(
            items.into_iter().map(Cow::Owned),
            policy,
            estimate_audio_token_count,
            boundaries,
            spill_dir,
            &mut FigureReceipts::default(),
        ),
    }
}

/// Apply the mixed-output policy to owned, premeasured parts. Audio keeps its original
/// token charge through truncation and storage. The charge for other parts is zero.
pub fn truncate_measured_tool_output(
    items: Vec<(FunctionCallOutputContentItem, usize)>,
    policy: TruncationPolicy,
) -> Vec<(FunctionCallOutputContentItem, usize)> {
    truncate_measured_output_iter(
        items
            .into_iter()
            .map(|(item, charge)| (Cow::Owned(item), charge)),
        policy,
        &mut [],
        /*spill_dir*/ None,
        &mut FigureReceipts::default(),
        |item, charge| (item, charge),
    )
}

fn truncate_output_iter<'a>(
    items: impl ExactSizeIterator<Item = Cow<'a, FunctionCallOutputContentItem>>,
    policy: TruncationPolicy,
    estimate_audio_token_count: impl Fn(&AudioReference) -> usize,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
    receipts: &mut FigureReceipts,
) -> Vec<FunctionCallOutputContentItem> {
    let measured = items.map(|item| {
        let charge = match item.as_ref() {
            FunctionCallOutputContentItem::InputAudio { audio } => {
                estimate_audio_token_count(audio)
            }
            _ => 0,
        };
        (item, charge)
    });
    truncate_measured_output_iter(
        measured,
        policy,
        boundaries,
        spill_dir,
        receipts,
        |item, _| item,
    )
}

/// Positions refer to the model projection, never the transcript payload.
#[derive(Default)]
pub struct FigureReceipts {
    positions: Vec<usize>,
    preserve_json: bool,
    discarded: u64,
    omitted: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FigureReceiptStats {
    pub retained: u64,
    pub omitted: u64,
    pub receipts_omitted: u64,
}

impl FigureReceipts {
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty() && self.discarded == 0
    }

    pub fn record(&mut self, position: usize) {
        self.positions.push(position);
    }

    pub fn discard(&mut self, count: u64) {
        self.discarded = self.discarded.saturating_add(count);
    }

    pub fn render(
        self,
        items: Vec<FunctionCallOutputContentItem>,
        max_tokens: usize,
        estimate_audio: impl Fn(&AudioReference) -> usize,
        boundaries: &mut [OutputBoundary],
        spill_dir: Option<&Path>,
    ) -> Vec<FunctionCallOutputContentItem> {
        self.render_with_stats(items, max_tokens, estimate_audio, boundaries, spill_dir)
            .0
    }

    pub fn render_with_stats(
        mut self,
        items: Vec<FunctionCallOutputContentItem>,
        max_tokens: usize,
        estimate_audio: impl Fn(&AudioReference) -> usize,
        boundaries: &mut [OutputBoundary],
        spill_dir: Option<&Path>,
    ) -> (Vec<FunctionCallOutputContentItem>, FigureReceiptStats) {
        let retained = self.positions.len() as u64;
        normalize_boundaries(&items, boundaries);
        self.preserve_json = items
            .iter()
            .all(|item| matches!(item, FunctionCallOutputContentItem::InputText { .. }));
        let mut result = truncate_output_iter(
            items.into_iter().map(Cow::Owned),
            TruncationPolicy::Tokens(max_tokens),
            estimate_audio,
            boundaries,
            spill_dir,
            &mut self,
        );
        if self.discarded != 0 || self.omitted != 0 {
            result.push(FunctionCallOutputContentItem::InputText {
                text: format!(
                    "[figures omitted: {}, receipts omitted: {}]",
                    self.discarded, self.omitted
                ),
            });
        }
        let stats = FigureReceiptStats {
            retained,
            omitted: self.discarded,
            receipts_omitted: self.omitted,
        };
        (result, stats)
    }
}

fn truncate_measured_output_iter<'a, T>(
    items: impl ExactSizeIterator<Item = (Cow<'a, FunctionCallOutputContentItem>, usize)>,
    policy: TruncationPolicy,
    boundaries: &mut [OutputBoundary],
    spill_dir: Option<&Path>,
    receipts: &mut FigureReceipts,
    emit: impl Fn(FunctionCallOutputContentItem, usize) -> T,
) -> Vec<T> {
    let mut out = Vec::with_capacity(items.len());
    let mut remaining_budget = match policy {
        TruncationPolicy::Bytes(_) => policy.byte_budget(),
        TruncationPolicy::Tokens(_) => policy.token_budget(),
    };
    let mut omitted_text_items = 0usize;
    let mut omitted_text_buf = String::new();
    let mut omitted_audio_items = 0usize;
    let mut next_boundary = 0;

    for (index, (item, audio_tokens)) in items.enumerate() {
        let item_out = out.len();
        let item_policy = match policy {
            TruncationPolicy::Bytes(_) => TruncationPolicy::Bytes(remaining_budget),
            TruncationPolicy::Tokens(_) => TruncationPolicy::Tokens(remaining_budget),
        };
        let mut text_edit = None;
        let keep = match item.as_ref() {
            FunctionCallOutputContentItem::InputText { .. }
                if receipts.positions.binary_search(&index).is_ok() =>
            {
                // Each canonical receipt costs five o200k_base tokens.
                if remaining_budget >= 5 {
                    remaining_budget -= 5;
                    true
                } else {
                    receipts.omitted += 1;
                    false
                }
            }
            // Empty text contributes no model content but still consumes an API array slot.
            FunctionCallOutputContentItem::InputText { text } if text.is_empty() => false,
            FunctionCallOutputContentItem::InputText { text } if remaining_budget == 0 => {
                omitted_text_items += 1;
                if spill_dir.is_some() {
                    if !omitted_text_buf.is_empty() {
                        omitted_text_buf.push('\n');
                    }
                    omitted_text_buf.push_str(text);
                }
                false
            }
            FunctionCallOutputContentItem::InputText { text } => {
                let cost = match policy {
                    TruncationPolicy::Bytes(_) => text.len(),
                    TruncationPolicy::Tokens(_) => approx_token_count(text),
                };
                if cost <= remaining_budget {
                    remaining_budget = remaining_budget.saturating_sub(cost);
                    true
                } else {
                    // Re-encoding JSON cannot preserve collector offsets inside this item.
                    let (snippet, edit) = if receipts.preserve_json
                        && !boundaries[next_boundary..]
                            .iter()
                            .take_while(|boundary| boundary.item_index == index)
                            .any(|boundary| boundary.text_offset != 0)
                        && let Some(json) = try_truncate_json_envelope(
                            text,
                            item_policy,
                            spill_dir,
                            &mut OutputCounts::default(),
                        ) {
                        (json, None)
                    } else {
                        truncate_text_with_plan(text, item_policy, spill_dir)
                    };
                    text_edit = edit;
                    if snippet.is_empty() {
                        omitted_text_items += 1;
                        if spill_dir.is_some() {
                            if !omitted_text_buf.is_empty() {
                                omitted_text_buf.push('\n');
                            }
                            omitted_text_buf.push_str(text);
                        }
                    } else {
                        out.push(emit(
                            FunctionCallOutputContentItem::InputText { text: snippet },
                            0,
                        ));
                    }
                    remaining_budget = 0;
                    false
                }
            }
            FunctionCallOutputContentItem::InputImage { .. }
            | FunctionCallOutputContentItem::EncryptedContent { .. } => true,
            FunctionCallOutputContentItem::InputAudio { .. } => {
                let cost = match policy {
                    TruncationPolicy::Bytes(_) => approx_bytes_for_tokens(audio_tokens),
                    TruncationPolicy::Tokens(_) => audio_tokens,
                };
                if cost <= remaining_budget {
                    remaining_budget = remaining_budget.saturating_sub(cost);
                    true
                } else {
                    omitted_audio_items += 1;
                    false
                }
            }
        };
        while let Some(boundary) = boundaries.get_mut(next_boundary)
            && boundary.item_index == index
        {
            boundary.item_index = item_out;
            if let Some(edit) = &text_edit {
                boundary.text_offset =
                    rendered_offset(edit, boundary.text_offset, /*header_bytes*/ 0);
            } else if !keep {
                boundary.text_offset = 0;
            }
            next_boundary += 1;
        }
        if keep {
            out.push(emit(item.into_owned(), audio_tokens));
        }
    }
    // End boundaries precede generated omission counts: counts are not original
    // content and must never move a collector notice away from its source.
    for boundary in &mut boundaries[next_boundary..] {
        boundary.item_index = out.len();
        boundary.text_offset = 0;
    }

    if omitted_text_items > 0 {
        let spill_suffix = spill_dir
            .filter(|_| !omitted_text_buf.is_empty())
            .and_then(|dir| spill_truncated_output(dir, &omitted_text_buf).ok())
            .map(|id| format!(" (id: {id})"))
            .unwrap_or_default();
        out.push(emit(
            FunctionCallOutputContentItem::InputText {
                text: format!("[omitted {omitted_text_items} text items{spill_suffix} ...]"),
            },
            0,
        ));
    }
    if omitted_audio_items > 0 {
        out.push(emit(
            FunctionCallOutputContentItem::InputText {
                text: format!("[omitted {omitted_audio_items} audio items ...]"),
            },
            0,
        ));
    }
    out
}

fn rendered_offset(edit: &TextTruncation, boundary: usize, header_bytes: usize) -> usize {
    if boundary == 0 {
        0
    } else if boundary <= edit.removed.start {
        header_bytes + boundary
    } else {
        header_bytes
            + edit.removed.start
            + edit.marker.len()
            + boundary.saturating_sub(edit.removed.end)
    }
}

pub fn approx_tokens_from_byte_count_i64(bytes: i64) -> i64 {
    if bytes <= 0 {
        return 0;
    }

    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
    i64::try_from(approx_tokens_from_byte_count(bytes)).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod truncate_tests;
