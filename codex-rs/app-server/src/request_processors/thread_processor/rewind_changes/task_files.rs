//! Bind task restoration to actual file-change items in the discarded suffix.
//! A missing store must not turn a known task edit into a history-only rewind.

use super::RewindEdits;
use super::THREAD_ITEMS_MAX_LIMIT;
use super::ThreadRequestProcessor;
use super::invalid_request;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::ThreadRevertTaskFiles;
use codex_change_history::ChangeHistoryError;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeScope;
use codex_change_history::FileState;
use codex_change_history::MutationDirection;
use codex_change_history::task_ledger;
use codex_protocol::ThreadId;
use codex_thread_store::ItemSortKey;
use codex_thread_store::ListItemsParams;
use codex_thread_store::ListItemsPosition;
use codex_thread_store::SortDirection;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;

const MISSING: &str = "Task history is missing or expired";
const AMBIGUOUS: &str = "Task edits cannot be separated at this message";

impl ThreadRequestProcessor {
    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn rewind_tasks(
        &self,
        thread_id: ThreadId,
        task_directory: Option<&std::path::Path>,
        turn: &str,
        item: Option<&str>,
    ) -> Result<Option<(RewindEdits, ThreadRevertTaskFiles)>, JSONRPCErrorError> {
        // A turn can contain steered messages and interleaved items from
        // other turns. Find its exact first visible item (or steering anchor)
        // instead of inferring the boundary from changes in turn id.
        let mut request = ListItemsParams {
            item_ids: item.map(|id| vec![id.to_owned()]),
            thread_id,
            turn_id: Some(turn.to_owned()),
            include_archived: false,
            position: None,
            page_size: 1,
            sort_direction: SortDirection::Asc,
            sort_key: ItemSortKey::CreatedAtOrdinal,
            after_updated_at_ordinal: None,
            before_updated_at_ordinal: None,
        };
        let Some(cut) = self
            .thread_store
            .list_items(request.clone())
            .await
            .map_err(super::change_error)?
            .items
            .into_iter()
            .next()
        else {
            // History replacement owns errors for missing turns/messages.
            return Ok(None);
        };
        request.item_ids = None;
        request.turn_id = None;
        request.page_size = THREAD_ITEMS_MAX_LIMIT;
        request.sort_direction = SortDirection::Desc;
        let mut anchors = HashMap::new();
        'pages: loop {
            let page = self
                .thread_store
                .list_items(request.clone())
                .await
                .map_err(super::change_error)?;
            for row in page.items {
                let at_cut = row.turn_id == turn && row.item_id == cut.item_id;
                if row.item_id.starts_with("task-ledger:")
                    && !row.item_id.starts_with("task-ledger:baseline:")
                {
                    let owner = row
                        .owner_thread_id
                        .ok_or_else(|| invalid_request(AMBIGUOUS))?;
                    if owner == thread_id && anchors.insert(row.item_id, row.turn_id).is_some() {
                        return Err(invalid_request(AMBIGUOUS));
                    }
                }
                if at_cut {
                    break 'pages;
                }
            }
            let Some(next) = page.next_cursor else {
                return Err(invalid_request(AMBIGUOUS));
            };
            request.position = Some(ListItemsPosition::Cursor(next));
        }
        if anchors.is_empty() {
            return Ok(None);
        }
        let task_directory = task_directory
            .ok_or_else(|| invalid_request(AMBIGUOUS))?
            .to_path_buf();
        let boundary = cut.created_at_ms;
        let dir = codex_protocol::shell_environment::change_history_path(
            &self.config.codex_home,
            thread_id.into(),
        );
        tokio::task::spawn_blocking(move || {
            task_plan(
                dir,
                &task_directory,
                thread_id.to_string(),
                anchors,
                boundary,
            )
            .map(Some)
        })
        .await
        .map_err(super::change_error)?
    }
}

fn task_plan(
    dir: PathBuf,
    task_directory: &std::path::Path,
    session_id: String,
    mut anchors: HashMap<String, String>,
    boundary: i64,
) -> Result<(RewindEdits, ThreadRevertTaskFiles), JSONRPCErrorError> {
    let store = ChangeHistoryStore::open_existing(dir).map_err(task_error)?;
    let ids: Vec<_> = store
        .list_entries()
        .map_err(super::change_error)?
        .into_iter()
        .filter(|entry| entry.thread_id == session_id && anchors.contains_key(&entry.call_id))
        .map(|entry| entry.id)
        .collect();
    if ids.len() != anchors.len() {
        return Err(invalid_request(MISSING));
    }
    let records = store.load_indexed_records(&ids).map_err(task_error)?;
    let mut endpoints = BTreeMap::new();
    for record in &records {
        let meta = &record.metadata;
        if meta.thread_id != session_id
            || meta.session_id != session_id
            || anchors.remove(&meta.call_id).as_ref() != Some(&meta.turn_id)
            || meta.turn_id.is_empty()
            || record.files.is_empty()
            || boundary <= 0
            || record.started_at_ms.is_none_or(|start| start < boundary)
        {
            return Err(invalid_request(AMBIGUOUS));
        }
        for file in &record.files {
            if file.scope != ChangeScope::TaskLedger
                || !task_ledger::matches(task_directory, &file.abs_path, &session_id)
                || file.abs_path.to_str() != Some(file.rel_path.as_str())
                || file.moved_from.is_some()
            {
                return Err(invalid_request(AMBIGUOUS));
            }
            let name = file
                .abs_path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| invalid_request(AMBIGUOUS))?;
            if meta.summary.as_deref() == Some("ledger external") {
                return Err(invalid_request(format!(
                    "Task file changed outside this thread: {name}"
                )));
            }
            endpoints
                .entry(name)
                .or_insert((&file.before, &file.after))
                .1 = &file.after;
        }
    }
    if !anchors.is_empty() {
        return Err(invalid_request(MISSING));
    }
    store
        .validate_workspace_mutation(MutationDirection::Revert, &records)
        .map_err(task_error)?;
    let mut restore = Vec::new();
    let mut delete = Vec::new();
    for (name, (before, after)) in endpoints {
        if before == after {
            continue;
        }
        if matches!(before, FileState::Missing) {
            delete.push(name.to_owned());
        } else {
            restore.push(name.to_owned());
        }
    }
    let preview = ThreadRevertTaskFiles {
        change_ids: ids.iter().map(ToString::to_string).collect(),
        restore,
        delete,
    };
    Ok((
        RewindEdits {
            store,
            session_id,
            records,
        },
        preview,
    ))
}

fn task_error(error: ChangeHistoryError) -> JSONRPCErrorError {
    match error {
        ChangeHistoryError::MissingStore(_) | ChangeHistoryError::MissingEvidence { .. } => {
            invalid_request(MISSING)
        }
        ChangeHistoryError::DriftConflict { path, reason } => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            invalid_request(format!("{name}: {reason}"))
        }
        other => super::change_error(other),
    }
}
