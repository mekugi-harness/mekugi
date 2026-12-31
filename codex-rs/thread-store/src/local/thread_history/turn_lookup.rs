use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::UserInput;
use codex_protocol::ThreadId;
use codex_protocol::items::UserMessageItem;
use codex_protocol::protocol::user_message_preview;
use futures::TryStreamExt;
use sqlx::Row;

use super::super::LocalThreadStore;
use super::super::rollout_lineage::RolloutLineage;
use super::super::rollout_lineage::RolloutLineageSegment;
use super::sqlite_integer;
use super::thread_history_error;
use crate::ThreadStoreError;
use crate::ThreadStoreResult;

/// Small causal index for change review. Only read prompts in the selected
/// thread, never delegate instructions or tool output.
pub struct ReviewTurn {
    pub thread_id: String,
    pub turn_id: String,
    pub root_turn_id: Option<String>,
    pub prompt: Option<String>,
}

impl LocalThreadStore {
    pub async fn review_turns(
        &self,
        selected: ThreadId,
        family: &[ThreadId],
    ) -> ThreadStoreResult<Vec<ReviewTurn>> {
        // History rows are keyed by physical rollout, not the logical
        // thread. Rewinds replace the leaf and retain only a parent prefix.
        let mut segments = Vec::new();
        for &member in family {
            let Ok(lineage) = self.resolve_rollout_lineage_for_history_page(member).await else {
                // A missing delegate must not suppress other members' labels.
                continue;
            };
            for segment in lineage.segments() {
                segments.push(serde_json::json!({
                    "member": member,
                    "rollout": segment.rollout_id(),
                    "start": segment.start_ordinal(),
                    "end": segment.end_ordinal(),
                }));
            }
        }
        let pool = self.thread_history_db().await?;
        let mut rows = sqlx::query(
            r#"
WITH segments AS (
    SELECT json_extract(value, '$.member') AS member,
           json_extract(value, '$.rollout') AS rollout,
           json_extract(value, '$.start') AS start_ordinal,
           json_extract(value, '$.end') AS end_ordinal
    FROM json_each(?2)
)
SELECT s.member AS thread_id, t.turn_id, t.root_turn_id,
       (SELECT substr(json_extract(value, '$.text'), 1, 512)
        FROM json_each(i.item_json, '$.content')
        WHERE json_extract(value, '$.type') = 'text' LIMIT 1) AS prompt
FROM segments AS s CROSS JOIN thread_turns AS t
LEFT JOIN thread_items AS i ON s.member = ?1
    AND i.thread_id = t.thread_id AND i.turn_id = t.turn_id
    AND i.item_id = t.first_user_item_id
    AND i.rollout_ordinal >= s.start_ordinal
    AND (s.end_ordinal IS NULL OR i.rollout_ordinal < s.end_ordinal)
WHERE t.thread_id = s.rollout AND t.rollout_ordinal >= s.start_ordinal
    AND (s.end_ordinal IS NULL OR t.rollout_ordinal < s.end_ordinal)
ORDER BY s.member, t.rollout_ordinal
            "#,
        )
        .bind(selected.to_string())
        .bind(serde_json::to_string(&segments).map_err(thread_history_error)?)
        .fetch(pool);
        let mut turns = Vec::new();
        while let Some(row) = rows.try_next().await.map_err(thread_history_error)? {
            let prompt: Option<String> = row.get("prompt");
            turns.push(ReviewTurn {
                thread_id: row.get("thread_id"),
                turn_id: row.get("turn_id"),
                root_turn_id: row.get("root_turn_id"),
                prompt: prompt.map(|text| {
                    codex_protocol::protocol::strip_user_message_prefix(&text)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(120)
                        .collect()
                }),
            });
        }
        Ok(turns)
    }
}

pub(in crate::local) struct TurnRow {
    pub rollout_id: ThreadId,
    pub rollout_ordinal: i64,
    pub rollout_byte_offset: Option<i64>,
    pub rollout_end_ordinal: Option<i64>,
    pub rollout_end_byte_offset: Option<i64>,
    pub status: String,
    pub root_turn_id: Option<String>,
    pub started_at: Option<i64>,
    pub first_user_item_id: Option<String>,
    pub final_agent_item_id: Option<String>,
}

pub(in crate::local) struct ItemRow {
    pub rollout_id: ThreadId,
    pub rollout_ordinal: u64,
    pub is_user_message: bool,
}

pub(in crate::local) async fn first_user_preview(
    store: &LocalThreadStore,
    prefix: &RolloutLineage,
) -> ThreadStoreResult<Option<String>> {
    let pool = store.thread_history_db().await?;
    for segment in prefix.for_history_page().await?.segments() {
        let mut messages = sqlx::query_scalar::<_, String>(
            r#"SELECT item_json FROM thread_items
               WHERE thread_id = ?1 AND rollout_ordinal >= ?2 AND rollout_ordinal < ?3
                 AND updated_at_ordinal < ?3
                 AND (item_type = 'userMessage'
                      OR (item_type = '' AND json_extract(item_json, '$.type') = 'userMessage'))
               ORDER BY rollout_ordinal"#,
        )
        .bind(segment.rollout_id().to_string())
        .bind(sqlite_integer(segment.start_ordinal(), "rollout ordinal")?)
        .bind(
            segment
                .end_ordinal()
                .map(|end| sqlite_integer(end, "rollout ordinal"))
                .transpose()?,
        )
        .fetch(pool);
        while let Some(json) = messages.try_next().await.map_err(thread_history_error)? {
            if let ThreadItemPayload::UserMessage {
                id,
                client_id,
                spilled_path,
                content,
            } = serde_json::from_str(&json).map_err(thread_history_error)?
            {
                let user = UserMessageItem {
                    id,
                    client_id,
                    spilled_path,
                    content: content.into_iter().map(UserInput::into_core).collect(),
                };
                if let Some(preview) = user_message_preview(&user.as_legacy_user_message_event()) {
                    return Ok(Some(preview));
                }
            }
        }
    }
    Ok(None)
}

pub(in crate::local) async fn find_source_turn(
    pool: &sqlx::SqlitePool,
    lineage: &RolloutLineage,
    turn_id: &str,
) -> ThreadStoreResult<TurnRow> {
    find_turn(pool, lineage.segments().iter(), turn_id).await
}

pub(in crate::local) async fn find_visible_turn(
    pool: &sqlx::SqlitePool,
    lineage: &RolloutLineage,
    turn_id: &str,
) -> ThreadStoreResult<TurnRow> {
    find_turn(pool, lineage.segments().iter().rev(), turn_id).await
}

pub(super) async fn find_turn<'a>(
    pool: &sqlx::SqlitePool,
    segments: impl Iterator<Item = &'a RolloutLineageSegment>,
    turn_id: &str,
) -> ThreadStoreResult<TurnRow> {
    for segment in segments {
        if let Some(row) = query_turn_row(pool, segment, turn_id).await? {
            return Ok(row);
        }
    }
    Err(ThreadStoreError::InvalidRequest {
        message: format!("turn not found: {turn_id}"),
    })
}

async fn query_turn_row(
    pool: &sqlx::SqlitePool,
    segment: &RolloutLineageSegment,
    turn_id: &str,
) -> ThreadStoreResult<Option<TurnRow>> {
    let end_ordinal = segment
        .end_ordinal()
        .map(|ordinal| sqlite_integer(ordinal, "rollout ordinal"))
        .transpose()?;
    sqlx::query(
        r#"
SELECT
    rollout_ordinal,
    rollout_byte_offset,
    rollout_end_ordinal,
    rollout_end_byte_offset,
    status,
    root_turn_id,
    started_at,
    first_user_item_id,
    final_agent_item_id
FROM thread_turns
WHERE thread_id = ?
  AND turn_id = ?
  AND rollout_ordinal >= ?
  AND (? IS NULL OR rollout_ordinal < ?)
        "#,
    )
    .bind(segment.rollout_id().to_string())
    .bind(turn_id)
    .bind(sqlite_integer(segment.start_ordinal(), "rollout ordinal")?)
    .bind(end_ordinal)
    .bind(end_ordinal)
    .fetch_optional(pool)
    .await
    .map_err(|err| ThreadStoreError::Internal {
        message: format!("failed to resolve logical turn: {err}"),
    })
    .map(|row| {
        row.map(|row| TurnRow {
            rollout_id: segment.rollout_id(),
            rollout_ordinal: row.get("rollout_ordinal"),
            rollout_byte_offset: row.get("rollout_byte_offset"),
            rollout_end_ordinal: row.get("rollout_end_ordinal"),
            rollout_end_byte_offset: row.get("rollout_end_byte_offset"),
            status: row.get("status"),
            root_turn_id: row.get("root_turn_id"),
            started_at: row.get("started_at"),
            first_user_item_id: row.get("first_user_item_id"),
            final_agent_item_id: row.get("final_agent_item_id"),
        })
    })
}

pub(in crate::local) async fn find_visible_item(
    pool: &sqlx::SqlitePool,
    lineage: &RolloutLineage,
    turn_id: &str,
    item_id: &str,
) -> ThreadStoreResult<ItemRow> {
    for segment in lineage.segments().iter().rev() {
        let end_ordinal = segment
            .end_ordinal()
            .map(|ordinal| sqlite_integer(ordinal, "rollout ordinal"))
            .transpose()?;
        let row = sqlx::query(
            r#"
SELECT
    rollout_ordinal,
    (item_type = 'userMessage'
        OR (item_type = '' AND json_extract(item_json, '$.type') = 'userMessage')) AS is_user_message
FROM thread_items
WHERE thread_id = ?
  AND turn_id = ?
  AND item_id = ?
  AND rollout_ordinal >= ?
  AND (? IS NULL OR rollout_ordinal < ?)
ORDER BY rollout_ordinal DESC
LIMIT 1
            "#,
        )
        .bind(segment.rollout_id().to_string())
        .bind(turn_id)
        .bind(item_id)
        .bind(sqlite_integer(segment.start_ordinal(), "rollout ordinal")?)
        .bind(end_ordinal)
        .bind(end_ordinal)
        .fetch_optional(pool)
        .await
        .map_err(|err| ThreadStoreError::Internal {
            message: format!("failed to resolve turn item: {err}"),
        })?;
        if let Some(row) = row {
            let rollout_ordinal: i64 = row.get("rollout_ordinal");
            let rollout_ordinal =
                u64::try_from(rollout_ordinal).map_err(|_| ThreadStoreError::Internal {
                    message: format!("invalid rollout ordinal for item {item_id}"),
                })?;
            let is_user_message: i64 = row.get("is_user_message");
            return Ok(ItemRow {
                rollout_id: segment.rollout_id(),
                rollout_ordinal,
                is_user_message: is_user_message != 0,
            });
        }
    }
    Err(ThreadStoreError::InvalidRequest {
        message: format!("item not found: {item_id}"),
    })
}

pub(in crate::local) async fn has_earlier_user_message(
    pool: &sqlx::SqlitePool,
    lineage: &RolloutLineage,
    turn_id: &str,
    before_ordinal: u64,
) -> ThreadStoreResult<bool> {
    for segment in lineage.segments() {
        let upper = segment
            .end_ordinal()
            .map_or(before_ordinal, |end| end.min(before_ordinal));
        if upper <= segment.start_ordinal() {
            continue;
        }
        let found = sqlx::query_scalar::<_, i64>(
            r#"
SELECT 1
FROM thread_items
WHERE thread_id = ?
  AND turn_id = ?
  AND rollout_ordinal >= ?
  AND rollout_ordinal < ?
  AND (item_type = 'userMessage'
       OR (item_type = '' AND json_extract(item_json, '$.type') = 'userMessage'))
LIMIT 1
            "#,
        )
        .bind(segment.rollout_id().to_string())
        .bind(turn_id)
        .bind(sqlite_integer(segment.start_ordinal(), "rollout ordinal")?)
        .bind(sqlite_integer(upper, "rollout ordinal")?)
        .fetch_optional(pool)
        .await
        .map_err(|err| ThreadStoreError::Internal {
            message: format!("failed to check earlier user messages: {err}"),
        })?;
        if found.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}
