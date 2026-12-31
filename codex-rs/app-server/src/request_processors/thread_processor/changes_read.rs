use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use base64::Engine as _;

use codex_app_server_protocol::ClientResponsePayload;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::ThreadChangeCallerCounts;
use codex_app_server_protocol::ThreadChangeCatalogState;
use codex_app_server_protocol::ThreadChangeFileDiff;
use codex_app_server_protocol::ThreadChangeOrigin;
use codex_app_server_protocol::ThreadChangeTurn;
use codex_app_server_protocol::ThreadChangesReadParams;
use codex_app_server_protocol::ThreadChangesReadResponse;
use codex_change_history::ChangeAuthor;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeRecord;
use codex_change_history::ChangeScope;
use codex_change_history::ComposedFileDiff;
use codex_change_history::CoverageStatus;
use codex_change_history::FileChangeKind;
use codex_change_history::FileEvidence;
use codex_change_history::LineCountCache;
use codex_change_history::LineCountQuery;
use codex_change_history::captured_diff_files;
use codex_change_history::captured_diff_range_by;
use codex_change_history::captured_file_stats;
use codex_change_history::compose_diff;
use codex_change_history::compose_endpoint_diff;
use codex_change_history::compose_selected_diff;
use codex_git_utils::DiffAttributeMatcher;
use codex_protocol::ThreadId;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::ReviewTurn;

use super::ThreadRequestProcessor;
use super::thread_read_view_error;
use crate::error_code::internal_error;
use crate::error_code::invalid_request;

// Account for JSON escaping, provenance and the JSON-RPC envelope, not just
// the bytes of unified diff text.
const CAPTURE_PAGE_BYTES: usize = 4 << 20;
const CAPTURE_PATCH_BYTES: usize = 512 << 10;
const MAX_RESPONSE_BYTES: usize = 60 << 20;

#[cfg(test)]
#[path = "changes_read_tests.rs"]
mod tests;

impl ThreadRequestProcessor {
    pub(crate) async fn thread_changes_read(
        &self,
        params: ThreadChangesReadParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let id = ThreadId::from_string(&params.thread_id)
            .map_err(|error| invalid_request(format!("invalid thread ID: {error}")))?;
        let (root, workspace) = if let Ok(thread) = self.thread_manager.get_thread(id).await {
            (
                thread.agent_root_id(),
                Some(thread.config().await.cwd.display().to_string()),
            )
        } else {
            let mut root = id;
            let mut workspace = None;
            loop {
                let stored = self
                    .read_stored_thread_for_read(root, /*include_history*/ false)
                    .await
                    .map_err(thread_read_view_error)?
                    .ok_or_else(|| invalid_request(format!("unknown thread: {root}")))?;
                if workspace.is_none() {
                    workspace = Some(stored.cwd.display().to_string());
                }
                match stored.parent_thread_id {
                    Some(parent) => root = parent,
                    None => break,
                }
            }
            (root, workspace)
        };
        let member_scope =
            if root == id && params.item_id.is_none() && params.receipt_item_ids.is_none() {
                None
            } else {
                Some(id.to_string())
            };
        let dir = codex_protocol::shell_environment::change_history_path(
            &self.config.codex_home,
            root.into(),
        );
        let cursor = params.cursor.as_deref().map(parse_cursor).transpose()?;
        let mut turns = Vec::new();
        if params.include_turns
            && cursor.is_none()
            && let Some(local) = self
                .thread_store
                .as_any()
                .downcast_ref::<LocalThreadStore>()
        {
            let family = if root == id {
                self.state_db_spawn_subtree_thread_ids(id)
                    .await
                    .unwrap_or_else(|_| vec![id])
            } else {
                vec![id]
            };
            // The change store remains readable even without a history projection.
            turns = local.review_turns(id, &family).await.unwrap_or_default();
        }
        let line_counts = self.line_counts.clone();
        let response = tokio::task::spawn_blocking(move || {
            read_changes(
                &line_counts,
                dir,
                workspace,
                member_scope,
                params,
                cursor,
                turns,
            )
        })
        .await
        .map_err(|error| internal_error(format!("could not read captured edits: {error}")))??;
        Ok(Some(ClientResponsePayload::ThreadChangesRead(response)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCursor {
    sequence: u64,
    offset: usize,
    patch_offset: usize,
    generated_bits: Option<(String, Vec<bool>)>,
}

const MAX_GENERATED_CURSOR_FILES: usize = 65_536;

fn parse_cursor(value: &str) -> Result<ParsedCursor, JSONRPCErrorError> {
    let invalid = || invalid_request("invalid captured edit cursor");
    let Some((sequence, rest)) = value.split_once(':') else {
        return Err(invalid());
    };
    let sequence = sequence.parse().map_err(|_| invalid())?;
    let (offset_str, tail) = match rest.split_once(':') {
        Some((offset, tail)) => (offset, Some(tail)),
        None => (rest, None),
    };
    let offset = offset_str.parse().map_err(|_| invalid())?;
    match tail {
        None => Ok(ParsedCursor {
            sequence,
            offset,
            patch_offset: 0,
            generated_bits: None,
        }),
        Some(tail) if tail.starts_with('g') => {
            let generated_bits = decode_generated_bits(tail).ok_or_else(invalid)?;
            Ok(ParsedCursor {
                sequence,
                offset,
                patch_offset: 0,
                generated_bits: Some((tail.to_string(), generated_bits)),
            })
        }
        Some(patch) => Ok(ParsedCursor {
            sequence,
            offset,
            patch_offset: patch.parse().map_err(|_| invalid())?,
            generated_bits: None,
        }),
    }
}

fn encode_generated_bits(flags: &[bool]) -> String {
    let mut bytes = vec![0u8; flags.len().div_ceil(8)];
    for (idx, &flag) in flags.iter().enumerate() {
        if flag {
            bytes[idx / 8] |= 1u8 << (idx % 8);
        }
    }
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    format!("g{}:{encoded}", flags.len())
}

fn decode_generated_bits(tail: &str) -> Option<Vec<bool>> {
    let (count_str, encoded) = tail.strip_prefix('g')?.split_once(':')?;
    let count: usize = count_str.parse().ok()?;
    if count > MAX_GENERATED_CURSOR_FILES {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()?;
    if bytes.len() != count.div_ceil(8) {
        return None;
    }
    if let Some(&last) = bytes.last() {
        let used = count % 8;
        if used != 0 && (last >> used) != 0 {
            return None;
        }
    }
    let mut flags = Vec::with_capacity(count);
    for idx in 0..count {
        flags.push((bytes[idx / 8] & (1u8 << (idx % 8))) != 0);
    }
    Some(flags)
}

fn format_composed_cursor(sequence: u64, offset: usize, partition: &str) -> String {
    format!("{sequence}:{offset}:{partition}")
}

fn read_changes(
    line_counts: &LineCountCache,
    dir: PathBuf,
    workspace: Option<String>,
    member_scope: Option<String>,
    params: ThreadChangesReadParams,
    cursor: Option<ParsedCursor>,
    turns: Vec<ReviewTurn>,
) -> Result<ThreadChangesReadResponse, JSONRPCErrorError> {
    if params.catalog_only && !params.per_capture {
        return Err(invalid_request("catalogOnly requires a per-capture review"));
    }
    if (params.catalog_only || params.paths.is_some())
        && (params.caller_counts_only || params.receipt_item_ids.is_some())
    {
        return Err(invalid_request(
            "catalogOnly and paths require a capture review",
        ));
    }
    let selected_paths: Option<HashSet<&Path>> = params
        .paths
        .as_ref()
        .map(|paths| paths.iter().map(Path::new).collect());
    if selected_paths
        .as_ref()
        .is_some_and(|paths| paths.iter().any(|path| !path.is_absolute()))
    {
        return Err(invalid_request("capture paths must be absolute"));
    }
    let read_error = |error| internal_error(format!("could not read captured edits: {error}"));
    let mut response = ThreadChangesReadResponse {
        thread_id: params.thread_id,
        turns: Vec::new(),
        workspace,
        changes: Vec::new(),
        files: Vec::new(),
        file_paths: Vec::new(),
        file_count: 0,
        next_cursor: None,
        incomplete: false,
        callers: Vec::new(),
        total_additions: if params.catalog_only { -1 } else { 0 },
        total_deletions: if params.catalog_only { -1 } else { 0 },
    };
    match std::fs::metadata(&dir) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(response),
        Err(error) => {
            return Err(internal_error(format!(
                "could not inspect captured edits: {error}"
            )));
        }
    }
    let store = ChangeHistoryStore::open_existing(&dir).map_err(read_error)?;
    let entries = store.list_entries().map_err(read_error)?;
    let is_first_page = cursor.is_none();
    let parsed_cursor = cursor.unwrap_or_else(|| ParsedCursor {
        sequence: entries.last().map_or(0, |entry| entry.sequence),
        offset: 0,
        patch_offset: 0,
        generated_bits: None,
    });
    let sequence = parsed_cursor.sequence;
    let offset = parsed_cursor.offset;
    let patch_offset = parsed_cursor.patch_offset;
    let (reused_partition, cursor_generated) = match parsed_cursor.generated_bits {
        Some((encoded, bits)) => (Some(encoded), Some(bits)),
        None => (None, None),
    };
    let receipt_ids = params
        .receipt_item_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect::<HashSet<_>>());
    let mode = if params.catalog_only {
        CapturePageMode::Catalog
    } else if receipt_ids.is_some() {
        CapturePageMode::Receipts
    } else {
        CapturePageMode::Patches
    };
    let capture_page = if mode != CapturePageMode::Patches {
        Some(params.limit.unwrap_or(100))
    } else {
        params.limit.filter(|_| params.per_capture)
    };
    if (patch_offset != 0 && (mode != CapturePageMode::Patches || capture_page.is_none()))
        || (cursor_generated.is_some() && capture_page.is_some())
    {
        return Err(invalid_request("invalid captured edit cursor"));
    }
    let include_external = params
        .include_external
        .unwrap_or(mode == CapturePageMode::Patches);
    let include_ephemeral = params.include_ephemeral.unwrap_or(false);
    let selected = params
        .change_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect::<HashSet<_>>());
    let ids: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            entry.sequence <= sequence
                && selected
                    .as_ref()
                    .is_none_or(|ids| ids.contains(entry.id.as_str()))
                && (include_ephemeral || !entry.ephemeral_only)
                && member_scope
                    .as_ref()
                    .is_none_or(|id| *id == entry.thread_id)
                && params
                    .item_id
                    .as_ref()
                    .is_none_or(|id| *id == entry.call_id)
                && receipt_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(entry.call_id.as_str()))
        })
        .map(|entry| entry.id)
        .collect();
    if ids.is_empty() {
        return Ok(response);
    }
    let mut records = store.load_indexed_records(&ids).map_err(read_error)?;
    records.retain_mut(|record| {
        if params.item_id.is_none() && (params.catalog_only || selected_paths.is_some()) {
            codex_change_history::normalize_review_moves(record);
        }
        let in_scope = |scope| match scope {
            codex_change_history::ChangeScope::Workspace => true,
            codex_change_history::ChangeScope::External => include_external,
            codex_change_history::ChangeScope::Ephemeral => include_ephemeral,
        };
        let roots = if !params.caller_counts_only && selected_paths.is_none() {
            record.tree_roots()
        } else {
            HashSet::new()
        };
        record.files.retain(|file| {
            file.is_reviewable()
                && (roots.is_empty()
                    || !file
                        .abs_path
                        .ancestors()
                        .skip(1)
                        .any(|path| roots.contains(path)))
                && selected_paths.as_ref().is_none_or(|paths| {
                    paths.contains(file.abs_path.as_path())
                        || (params.item_id.is_none()
                            && file.moved_from.as_ref().is_some_and(|from| {
                                paths.contains(record.metadata.workspace_root.join(from).as_path())
                            }))
                })
                && in_scope(file.scope)
        });
        !record.files.is_empty() || (record.incomplete.is_some() && selected_paths.is_none())
    });
    if let Some(caller) = params.caller_thread_id.as_ref() {
        records.retain(|record| author_thread(record).as_ref() == Some(caller));
    }
    response.incomplete = records.iter().any(|r| r.incomplete.is_some());
    if params.include_turns && is_first_page {
        response.turns = review_groups(
            &response.thread_id,
            turns,
            &records,
            (!params.catalog_only).then(|| line_counts.query(&store)),
        )?;
    }
    if params.caller_counts_only {
        let mut query = line_counts.query(&store);
        let totals = query.workspace_totals(&records).map_err(read_error)?;
        response.file_count = totals.files as u32;
        response.incomplete = totals.incomplete;
        (response.total_additions, response.total_deletions) = if totals.incomplete {
            (-1, -1)
        } else {
            (totals.additions as i64, totals.deletions as i64)
        };
        response.callers = caller_counts(&mut query, records)?;
        return Ok(response);
    }
    let mut attrs = WorkspaceAttributeCache::default();
    if let Some(limit) = capture_page {
        if selected_paths.is_none() || params.catalog_only {
            records.reverse();
        }
        read_capture_page(
            &store,
            &records,
            &mut response,
            (sequence, offset, patch_offset),
            limit.clamp(1, if params.catalog_only { 4096 } else { 100 }) as usize,
            mode,
            &mut attrs,
        )?;
        return Ok(response);
    }
    let separate = params.per_capture || params.caller_thread_id.is_some();
    let fallback_workspace = response.workspace.as_deref().map(Path::new);
    let mut pre_partition_flags: Vec<bool> = Vec::new();
    let mut composed: Vec<(ComposedFileDiff, bool)> = Vec::new();
    if separate {
        let mut ordered: Vec<(ComposedFileDiff, &Path)> = Vec::new();
        for record in records.iter().rev() {
            let effects =
                compose_diff(&store, std::slice::from_ref(record), &[]).map_err(read_error)?;
            let root = record.metadata.workspace_root.as_path();
            ordered.extend(effects.into_iter().map(|diff| (diff, root)));
        }
        if let Some(flags) = cursor_generated {
            if flags.len() != ordered.len() {
                return Err(invalid_request("invalid captured edit cursor"));
            }
            pre_partition_flags = flags;
            composed = ordered
                .into_iter()
                .zip(pre_partition_flags.iter().copied())
                .map(|((diff, _), generated)| (diff, generated))
                .collect();
        } else {
            pre_partition_flags.reserve(ordered.len());
            for (diff, root) in ordered {
                let generated =
                    attrs.is_generated(diff.stats.scope, Some(root), &diff.stats.abs_path);
                pre_partition_flags.push(generated);
                composed.push((diff, generated));
            }
        }
        if !params.per_capture {
            composed.sort_by_key(|(_, generated)| *generated);
        }
    } else {
        let diffs = if selected_paths.is_some() {
            compose_endpoint_diff(&store, &records)
        } else if selected.is_some() {
            compose_selected_diff(&store, &records)
        } else {
            compose_diff(&store, &records, &[])
        }
        .map_err(read_error)?;
        let record_meta: HashMap<_, _> = records
            .iter()
            .map(|record| {
                (
                    record.id.as_str(),
                    (record.sequence, record.metadata.workspace_root.as_path()),
                )
            })
            .collect();
        // Cache each file's sequence and workspace once, then sort into a
        // deterministic pre-partition order so bitset positions map 1:1.
        let mut indexed: Vec<_> = diffs
            .into_iter()
            .map(|diff| {
                let meta = diff
                    .stats
                    .change_ids
                    .last()
                    .and_then(|id| record_meta.get(id.as_str()).copied());
                (diff, meta.map(|(seq, _)| seq), meta.map(|(_, root)| root))
            })
            .collect();
        indexed.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.stats.abs_path.cmp(&b.0.stats.abs_path))
        });
        if let Some(flags) = cursor_generated {
            if flags.len() != indexed.len() {
                return Err(invalid_request("invalid captured edit cursor"));
            }
            pre_partition_flags = flags;
            composed = indexed
                .into_iter()
                .zip(pre_partition_flags.iter().copied())
                .map(|((diff, _, _), generated)| (diff, generated))
                .collect();
        } else {
            pre_partition_flags.reserve(indexed.len());
            composed = indexed
                .into_iter()
                .map(|(diff, _, root)| {
                    let workspace_root = root.or(fallback_workspace);
                    let generated =
                        attrs.is_generated(diff.stats.scope, workspace_root, &diff.stats.abs_path);
                    pre_partition_flags.push(generated);
                    (diff, generated)
                })
                .collect();
        }
        composed.sort_by_key(|(_, generated)| *generated);
    }
    response.file_count = composed.len() as u32;
    if is_first_page {
        let mut seen_paths = HashSet::new();
        response.file_paths = composed
            .iter()
            .map(|(diff, _)| diff.stats.abs_path.display().to_string())
            .filter(|path| seen_paths.insert(path.clone()))
            .collect();
    }
    response.total_additions = composed
        .iter()
        .map(|(diff, _)| diff.stats.additions as i64)
        .sum();
    response.total_deletions = composed
        .iter()
        .map(|(diff, _)| diff.stats.deletions as i64)
        .sum();
    response.incomplete |= composed
        .iter()
        .any(|(diff, _)| !diff.stats.coverage_notes.is_empty());
    // Freeze the generated partition in every composed continuation cursor so
    // live .gitattributes edits cannot shift files across page boundaries.
    let limit = params
        .limit
        .map_or(usize::MAX, |limit| limit.clamp(1, 100) as usize);
    let end = offset.saturating_add(limit);
    let partition_cursor = if params.limit.is_some() && composed.len() > 1 {
        if composed.len() > MAX_GENERATED_CURSOR_FILES {
            return Err(invalid_request(
                "Saved Diff exceeds the paginated cursor limit",
            ));
        }
        Some(reused_partition.unwrap_or_else(|| encode_generated_bits(&pre_partition_flags)))
    } else {
        None
    };
    if end < composed.len() {
        let partition = partition_cursor
            .as_deref()
            .ok_or_else(|| invalid_request("Saved Diff exceeds the paginated cursor limit"))?;
        response.next_cursor = Some(format_composed_cursor(sequence, end, partition));
    }
    let mut page_ids = HashSet::new();
    for (diff, generated) in composed.into_iter().skip(offset).take(limit) {
        page_ids.extend(diff.stats.change_ids.iter().cloned());
        response.files.push(wire_file(diff, generated));
    }
    let all_origins = params.limit.is_none() && is_first_page;
    let caller_index = is_first_page
        && selected.is_none()
        && !separate
        && params.item_id.is_none()
        && selected_paths.is_none();
    for record in &records {
        let show = all_origins || page_ids.contains(&record.id);
        if show {
            response
                .changes
                .push(wire_origin(record, origin_paths(record)));
        }
    }
    if caller_index {
        response.callers = caller_counts(&mut line_counts.query(&store), records)?;
    }
    if params.limit.is_some() {
        bound_review_page(&mut response, sequence, offset, partition_cursor.as_deref())?;
    } else if serde_json::to_writer(JsonBudget(MAX_RESPONSE_BYTES), &response).is_err() {
        return Err(invalid_request(
            "Saved Diff exceeds the response limit; request a smaller page or capture",
        ));
    }
    Ok(response)
}

fn bound_review_page(
    response: &mut ThreadChangesReadResponse,
    sequence: u64,
    offset: usize,
    partition_cursor: Option<&str>,
) -> Result<(), JSONRPCErrorError> {
    let files = std::mem::take(&mut response.files);
    let origins = std::mem::take(&mut response.changes);
    let origin_indices: HashMap<_, _> = origins
        .iter()
        .enumerate()
        .map(|(index, origin)| (origin.change_id.as_str(), index))
        .collect();
    let mut included = HashSet::new();
    let metadata_error = || invalid_request("Saved Diff metadata exceeds the response limit");
    // Account for the summary once, then each file and each distinct origin
    // that would be added. Leave room for a replacement cursor and the envelope.
    let cursor_reserve = 1024 + partition_cursor.map_or(0, str::len);
    let mut budget = JsonBudget(
        MAX_RESPONSE_BYTES
            .checked_sub(cursor_reserve)
            .ok_or_else(metadata_error)?,
    );
    serde_json::to_writer(&mut budget, &*response).map_err(|_| metadata_error())?;
    for (index, mut file) in files.into_iter().enumerate() {
        let added: Vec<_> = file
            .change_ids
            .iter()
            .filter_map(|id| origin_indices.get(id.as_str()).copied())
            .filter(|index| !included.contains(index))
            .collect();
        let new_origins: Vec<_> = added.iter().map(|&index| &origins[index]).collect();
        let mut remaining = budget;
        if serde_json::to_writer(&mut remaining, &(&file, &new_origins)).is_err() {
            if !response.files.is_empty() {
                let partition = partition_cursor.ok_or_else(metadata_error)?;
                response.next_cursor =
                    Some(format_composed_cursor(sequence, offset + index, partition));
                break;
            }
            // A patch that cannot fit on its own must not block the rest of
            // the review. Its provenance and counts remain available.
            file.unified_diff = String::new();
            file.coverage_notes
                .push("Patch exceeds the Saved Diff display limit.".to_string());
            remaining = budget;
            serde_json::to_writer(&mut remaining, &(&file, &new_origins))
                .map_err(|_| metadata_error())?;
        }
        budget = remaining;
        included.extend(added);
        response.files.push(file);
    }
    response.changes = origins
        .into_iter()
        .enumerate()
        .filter_map(|(index, origin)| included.contains(&index).then_some(origin))
        .collect();
    Ok(())
}

#[derive(Default)]
struct WorkspaceAttributeCache {
    matchers: HashMap<PathBuf, Option<DiffAttributeMatcher>>,
}

impl WorkspaceAttributeCache {
    fn is_generated(
        &mut self,
        scope: ChangeScope,
        workspace_root: Option<&Path>,
        abs_path: &Path,
    ) -> bool {
        if scope != ChangeScope::Workspace {
            return false;
        }
        let Some(root) = workspace_root else {
            return false;
        };
        if !self.matchers.contains_key(root) {
            self.matchers
                .insert(root.to_path_buf(), DiffAttributeMatcher::open(root));
        }
        self.matchers
            .get_mut(root)
            .and_then(Option::as_mut)
            .is_some_and(|matcher| matcher.is_generated_or_ignored(abs_path))
    }
}

fn wire_file(diff: ComposedFileDiff, generated: bool) -> ThreadChangeFileDiff {
    let stats = diff.stats;
    ThreadChangeFileDiff {
        catalog_state: None,
        path: stats.rel_path,
        absolute_path: stats.abs_path.display().to_string(),
        change_ids: stats
            .change_ids
            .into_iter()
            .map(|id| id.to_string())
            .collect(),
        moved_from: stats.moved_from,
        status: stats.status.to_string(),
        unified_diff: diff.unified_diff,
        additions: stats.additions as i64,
        deletions: stats.deletions as i64,
        is_binary: stats.is_binary,
        coverage_notes: stats.coverage_notes,
        scope: stats.scope.as_str().to_string(),
        generated,
    }
}

fn wire_origin(record: &ChangeRecord, paths: Vec<String>) -> ThreadChangeOrigin {
    let (source_kind, source_label) = record.metadata.source_kind.review_source();
    ThreadChangeOrigin {
        change_id: record.id.to_string(),
        sequence: record.sequence,
        thread_id: record.metadata.thread_id.clone(),
        author_thread_id: author_thread(record),
        turn_id: record.metadata.turn_id.clone(),
        item_id: record.metadata.call_id.clone(),
        workspace: record.metadata.workspace_root.display().to_string(),
        source_kind: source_kind.to_string(),
        source_label: source_label.to_string(),
        created_at: record.metadata.created_at,
        paths,
        incomplete: record.incomplete.is_some()
            || record.files.iter().any(|file| !file.coverage.is_complete()),
    }
}

fn origin_paths(record: &ChangeRecord) -> Vec<String> {
    let mut seen = HashSet::new();
    record
        .files
        .iter()
        .filter(|file| seen.insert(file.rel_path.as_str()))
        .map(|file| file.rel_path.clone())
        .collect()
}

fn format_capture_cursor(sequence: u64, index: usize, patch_offset: usize) -> String {
    if patch_offset == 0 {
        format!("{sequence}:{index}")
    } else {
        format!("{sequence}:{index}:{patch_offset}")
    }
}

fn json_escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0c' | '\n' | '\r' | '\t' => 2,
        ch if (ch as u32) < 0x20 => 6,
        ch => ch.len_utf8(),
    }
}

fn json_encoded_len<T: serde::Serialize>(value: &T) -> Option<usize> {
    let mut counter = JsonBudget(usize::MAX);
    serde_json::to_writer(&mut counter, value).ok()?;
    Some(usize::MAX - counter.0)
}

#[derive(PartialEq, Eq)]
enum CapturePageMode {
    Patches,
    Receipts,
    Catalog,
}

fn capture_metadata(
    record: &ChangeRecord,
    files: &[&FileEvidence],
    mode: &CapturePageMode,
    generated: bool,
) -> ThreadChangeFileDiff {
    let first = files[0];
    let coverage_notes = files
        .iter()
        .filter_map(|file| match &file.coverage {
            CoverageStatus::Complete => None,
            CoverageStatus::Partial { reason } => {
                Some(format!("{}: partial ({reason})", record.id))
            }
            CoverageStatus::MissingBaseline { reason } => {
                Some(format!("{}: missing baseline ({reason})", record.id))
            }
        })
        .chain(record.incomplete.iter().cloned())
        .collect();
    ThreadChangeFileDiff {
        catalog_state: (*mode == CapturePageMode::Catalog).then(|| ThreadChangeCatalogState {
            before: first.before.review_identity(),
            after: first.after.review_identity(),
        }),
        path: first.rel_path.clone(),
        absolute_path: first.abs_path.display().to_string(),
        change_ids: vec![record.id.to_string()],
        moved_from: first.moved_from.clone(),
        status: match first.kind {
            FileChangeKind::Add => "A",
            FileChangeKind::Modify => "M",
            FileChangeKind::Delete => "D",
            FileChangeKind::Move { .. } => "R",
        }
        .to_string(),
        unified_diff: String::new(),
        additions: -1,
        deletions: -1,
        is_binary: files.iter().any(|file| file.is_binary()),
        coverage_notes,
        scope: first.scope.as_str().to_string(),
        generated,
    }
}

fn read_capture_page(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    response: &mut ThreadChangesReadResponse,
    cursor: (u64, usize, usize),
    limit: usize,
    mode: CapturePageMode,
    attrs: &mut WorkspaceAttributeCache,
) -> Result<(), JSONRPCErrorError> {
    let (sequence, offset, patch_offset) = cursor;
    let captured_files: Vec<_> = records
        .iter()
        .flat_map(|record| captured_diff_files(record).map(move |files| (record, files)))
        .collect();
    response.file_count = captured_files.len() as u32;
    if patch_offset != 0 && offset >= captured_files.len() {
        return Err(invalid_request("invalid captured edit cursor"));
    }
    // Leave room for the continuation, page totals and RPC envelope.
    let mut budget = JsonBudget(CAPTURE_PAGE_BYTES - 1024);
    serde_json::to_writer(&mut budget, &*response)
        .map_err(|_| invalid_request("captured edit metadata exceeds the response limit"))?;
    let mut last_origin_is_full = false;
    for (index, (record, files)) in captured_files.into_iter().enumerate().skip(offset) {
        let start = if index == offset { patch_offset } else { 0 };
        if response.files.len() == limit {
            response.next_cursor = Some(format_capture_cursor(sequence, index, start));
            break;
        }
        let need_origin = response
            .changes
            .last()
            .filter(|previous| previous.change_id == record.id.as_str())
            .is_none();
        let generated = attrs.is_generated(
            files[0].scope,
            Some(record.metadata.workspace_root.as_path()),
            &files[0].abs_path,
        );
        let metadata = capture_metadata(record, &files, &mode, generated);
        let file_meta_reserve = json_encoded_len(&metadata)
            .unwrap_or(usize::MAX)
            .saturating_add(64);
        let (origin, origin_is_full, origin_cost) =
            if need_origin && mode == CapturePageMode::Catalog {
                let origin = wire_origin(record, vec![metadata.path.clone()]);
                let cost = json_encoded_len(&origin).unwrap_or(usize::MAX);
                (Some(origin), false, cost)
            } else if need_origin {
                let full = wire_origin(record, origin_paths(record));
                let full_cost = json_encoded_len(&full).unwrap_or(usize::MAX);
                if full_cost
                    .saturating_add(file_meta_reserve)
                    .saturating_add(64)
                    <= budget.0
                {
                    (Some(full), true, full_cost)
                } else if response.files.is_empty() {
                    // If a capture's complete path list alone exceeds the page budget on a fresh
                    // page, fall back to per-page paths so Saved Diff can still paginate and
                    // clients can merge origin.paths across pages.
                    let minimal = wire_origin(record, vec![files[0].rel_path.clone()]);
                    let minimal_cost = json_encoded_len(&minimal).unwrap_or(usize::MAX);
                    (Some(minimal), false, minimal_cost)
                } else {
                    response.next_cursor = Some(format_capture_cursor(sequence, index, start));
                    break;
                }
            } else {
                let path_cost = if last_origin_is_full {
                    0
                } else {
                    json_encoded_len(&files[0].rel_path).unwrap_or(usize::MAX) + 2
                };
                (None, last_origin_is_full, path_cost)
            };
        let Some(available_diff_budget) = budget
            .0
            .checked_sub(origin_cost.saturating_add(file_meta_reserve))
        else {
            if response.files.is_empty() {
                return Err(invalid_request(
                    "captured edit metadata exceeds the response limit",
                ));
            }
            response.next_cursor = Some(format_capture_cursor(sequence, index, start));
            break;
        };
        if available_diff_budget < 64 && !response.files.is_empty() {
            response.next_cursor = Some(format_capture_cursor(sequence, index, start));
            break;
        }
        let (file, next_patch) = match mode {
            CapturePageMode::Catalog => (metadata, None),
            CapturePageMode::Receipts => {
                let stats = captured_file_stats(store, record, &files)
                    .map_err(|error| {
                        internal_error(format!("could not read captured edits: {error}"))
                    })?
                    .ok_or_else(|| invalid_request("invalid captured edit cursor"))?;
                let mut file = wire_file(
                    ComposedFileDiff {
                        stats,
                        unified_diff: String::new(),
                    },
                    generated,
                );
                if let [entry] = files.as_slice()
                    && file.coverage_notes.is_empty()
                    && record.incomplete.is_none()
                {
                    file.catalog_state = entry
                        .receipt_identities()
                        .map(|(before, after)| ThreadChangeCatalogState { before, after });
                }
                (file, None)
            }
            CapturePageMode::Patches => {
                let (diff, next) = captured_diff_range_by(
                    store,
                    record,
                    &files,
                    start,
                    available_diff_budget,
                    json_escaped_char_len,
                )
                .map_err(|error| internal_error(format!("could not read captured edits: {error}")))?
                .ok_or_else(|| invalid_request("invalid captured edit cursor"))?;
                (wire_file(diff, generated), next)
            }
        };
        if next_patch.is_some()
            && file.unified_diff.len() < CAPTURE_PATCH_BYTES
            && !response.files.is_empty()
        {
            // Avoid splitting a small or escape-heavy file at the tail of a non-empty page
            // when it cannot fit even one slice; start it cleanly on the next page instead.
            response.next_cursor = Some(format_capture_cursor(sequence, index, start));
            break;
        }
        if next_patch.is_some() && file.unified_diff.is_empty() {
            return Err(invalid_request(
                "captured edit metadata exceeds the response limit",
            ));
        }
        let mut next_budget = budget;
        // Reserve punctuation as well as the encoded file and its origin.
        let encoded = match origin.as_ref() {
            Some(origin) => serde_json::to_writer(&mut next_budget, &(&file, origin)),
            None if origin_is_full => serde_json::to_writer(&mut next_budget, &(&file, "")),
            None => serde_json::to_writer(&mut next_budget, &(&file, &file.path)),
        };
        if encoded.is_err() {
            if response.files.is_empty() {
                return Err(invalid_request(
                    "captured edit metadata exceeds the response limit",
                ));
            }
            response.next_cursor = Some(format_capture_cursor(sequence, index, start));
            break;
        }
        budget = next_budget;
        if let Some(origin) = origin {
            response.changes.push(origin);
            last_origin_is_full = origin_is_full;
        } else if !last_origin_is_full
            && let Some(previous) = response.changes.last_mut()
            && (mode == CapturePageMode::Catalog
                || !previous.paths.iter().any(|path| path == &file.path))
        {
            previous.paths.push(file.path.clone());
        }
        response.incomplete |= !file.coverage_notes.is_empty();
        if start == 0 && mode != CapturePageMode::Catalog {
            response.total_additions += file.additions;
            response.total_deletions += file.deletions;
        }
        response.files.push(file);
        if let Some(next) = next_patch {
            response.next_cursor = Some(format_capture_cursor(sequence, index, next));
            break;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct JsonBudget(usize);

impl io::Write for JsonBudget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("saved diff response exceeds its byte budget"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Group before composition: a correction can cancel an earlier turn's entire
// patch. Completion order is not a turn boundary (background shells, agents).
fn review_groups(
    thread: &str,
    turns: Vec<ReviewTurn>,
    records: &[ChangeRecord],
    mut counts: Option<LineCountQuery<'_>>,
) -> Result<Vec<ThreadChangeTurn>, JSONRPCErrorError> {
    let mut labels = HashMap::new();
    let mut roots = HashMap::new();
    for turn in &turns {
        // An automatic continuation with a causal parent is not another
        // user turn. When inspecting a delegate, number its own local turns.
        if turn.thread_id == thread
            && turn
                .root_turn_id
                .as_ref()
                .is_none_or(|root| root == &turn.turn_id || !labels.contains_key(root.as_str()))
        {
            let number = labels.len() as u32 + 1;
            labels
                .entry(turn.turn_id.as_str())
                .or_insert((number, turn.prompt.as_ref()));
        }
        if let Some(root) = turn.root_turn_id.as_deref() {
            roots.insert((turn.thread_id.as_str(), turn.turn_id.as_str()), root);
        }
    }
    let mut groups = Vec::<Vec<&ChangeRecord>>::new();
    let mut indices = HashMap::new();
    for record in records {
        if record.files.is_empty() {
            continue;
        }
        let member = record.metadata.thread_id.as_str();
        let turn = record.metadata.turn_id.as_str();
        let root = roots
            .get(&(member, turn))
            .copied()
            .filter(|id| labels.contains_key(id))
            .unwrap_or(if member == thread { turn } else { "" });
        let index = *indices.entry(root).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[index].push(record);
    }
    let mut result = Vec::new();
    let mut ordered = indices.into_iter().collect::<Vec<_>>();
    ordered.sort_by_key(|(id, index)| {
        std::cmp::Reverse((
            !id.is_empty(),
            labels.get(id).map_or(0, |(number, _)| *number),
            *index,
        ))
    });
    for (id, index) in ordered {
        let group = &groups[index];
        let mut paths = std::collections::BTreeSet::new();
        // A metadata catalog already pages every path. Don't duplicate
        // those paths in its first page, which has a smaller byte budget.
        let totals =
            if let Some(query) = &mut counts {
                for record in group {
                    paths.extend(record.files.iter().map(|file| &file.abs_path));
                }
                Some(query.caller_totals(group.iter().copied()).map_err(|err| {
                    internal_error(format!("could not count turn changes: {err}"))
                })?)
            } else {
                None
            };
        let label = labels.get(id);
        result.push(ThreadChangeTurn {
            turn_id: id.to_string(),
            number: label.map(|(number, _)| *number),
            prompt: label.and_then(|(_, prompt)| prompt.cloned()),
            change_ids: group.iter().map(|record| record.id.to_string()).collect(),
            file_paths: paths
                .into_iter()
                .map(|path| path.display().to_string())
                .collect(),
            additions: totals.map(|(_, added, _)| added as i64),
            deletions: totals.map(|(_, _, removed)| removed as i64),
        });
    }
    Ok(result)
}

fn caller_counts(
    query: &mut LineCountQuery<'_>,
    records: Vec<ChangeRecord>,
) -> Result<Vec<ThreadChangeCallerCounts>, JSONRPCErrorError> {
    let mut callers = BTreeMap::<String, Vec<ChangeRecord>>::new();
    for record in records {
        if let Some(author) = author_thread(&record) {
            callers.entry(author).or_default().push(record);
        }
    }
    let mut counts = Vec::new();
    for (thread_id, records) in callers {
        let (file_count, additions, deletions) = query
            .caller_totals(&records)
            .map_err(|err| internal_error(format!("could not read captured edits: {err}")))?;
        counts.push(ThreadChangeCallerCounts {
            thread_id,
            file_count: file_count as u32,
            additions: additions as i64,
            deletions: deletions as i64,
        });
    }
    Ok(counts)
}

fn author_thread(record: &ChangeRecord) -> Option<String> {
    match record.metadata.effective_author() {
        ChangeAuthor::Agent { thread_id } => Some(thread_id),
        ChangeAuthor::Unattributed => None,
    }
}
