//! Durable binding state for threads backed by an external turn runner
//! (e.g. `gemini-web`), stored alongside `threads` so `codex-state` remains
//! the single source of truth.

use super::StateRuntime;
use crate::sqlite::SqliteWriteQueryExt;
use chrono::Utc;
use codex_protocol::ThreadId;
use sqlx::Row;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadExternalBackend {
    pub thread_id: ThreadId,
    pub backend_kind: String,
    pub remote_session_id: Option<String>,
    pub remote_response_id: Option<String>,
    pub remote_choice_id: Option<String>,
    pub continuation_token: Option<String>,
    pub account_id: Option<String>,
    pub pending_preload_json: Option<String>,
    pub backend_metadata_json: Option<String>,
    pub updated_at: i64,
}

impl StateRuntime {
    #[tracing::instrument(skip(self))]
    pub async fn get_thread_external_backend(
        &self,
        thread_id: ThreadId,
    ) -> anyhow::Result<Option<ThreadExternalBackend>> {
        let row = sqlx::query(
            "SELECT thread_id, backend_kind, remote_session_id, remote_response_id,
                    remote_choice_id, continuation_token, account_id, pending_preload_json,
                    backend_metadata_json, updated_at
             FROM thread_external_backends
             WHERE thread_id = ?",
        )
        .bind(thread_id.to_string())
        .fetch_optional(self.pool.as_ref())
        .await?;

        row.map(|row| {
            let raw_id: String = row.try_get("thread_id")?;
            Ok(ThreadExternalBackend {
                thread_id: ThreadId::from_string(&raw_id)?,
                backend_kind: row.try_get("backend_kind")?,
                remote_session_id: row.try_get("remote_session_id")?,
                remote_response_id: row.try_get("remote_response_id")?,
                remote_choice_id: row.try_get("remote_choice_id")?,
                continuation_token: row.try_get("continuation_token")?,
                account_id: row.try_get("account_id")?,
                pending_preload_json: row.try_get("pending_preload_json")?,
                backend_metadata_json: row.try_get("backend_metadata_json")?,
                updated_at: row.try_get("updated_at")?,
            })
        })
        .transpose()
    }

    #[tracing::instrument(skip(self, record))]
    pub async fn upsert_thread_external_backend(
        &self,
        record: &ThreadExternalBackend,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO thread_external_backends (
                thread_id, backend_kind, remote_session_id, remote_response_id,
                remote_choice_id, continuation_token, account_id, pending_preload_json,
                backend_metadata_json, updated_at
             )
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(thread_id) DO UPDATE SET
                backend_kind = excluded.backend_kind,
                remote_session_id = excluded.remote_session_id,
                remote_response_id = excluded.remote_response_id,
                remote_choice_id = excluded.remote_choice_id,
                continuation_token = excluded.continuation_token,
                account_id = excluded.account_id,
                pending_preload_json = excluded.pending_preload_json,
                backend_metadata_json = excluded.backend_metadata_json,
                updated_at = excluded.updated_at",
        )
        .bind(record.thread_id.to_string())
        .bind(&record.backend_kind)
        .bind(&record.remote_session_id)
        .bind(&record.remote_response_id)
        .bind(&record.remote_choice_id)
        .bind(&record.continuation_token)
        .bind(&record.account_id)
        .bind(&record.pending_preload_json)
        .bind(&record.backend_metadata_json)
        .bind(record.updated_at)
        .execute_with_busy_retry(&self.pool)
        .await?;
        Ok(())
    }

    #[tracing::instrument(skip(self, continuation_token))]
    pub async fn update_thread_external_remote_cursor(
        &self,
        thread_id: ThreadId,
        remote_session_id: Option<&str>,
        remote_response_id: Option<&str>,
        remote_choice_id: Option<&str>,
        continuation_token: Option<&str>,
        account_id: Option<&str>,
    ) -> anyhow::Result<bool> {
        let now = Utc::now().timestamp();
        let res = sqlx::query(
            "UPDATE thread_external_backends
             SET remote_session_id = ?,
                 remote_response_id = ?,
                 remote_choice_id = ?,
                 continuation_token = ?,
                 account_id = COALESCE(?, account_id),
                 pending_preload_json = NULL,
                 updated_at = ?
             WHERE thread_id = ?",
        )
        .bind(remote_session_id)
        .bind(remote_response_id)
        .bind(remote_choice_id)
        .bind(continuation_token)
        .bind(account_id)
        .bind(now)
        .bind(thread_id.to_string())
        .execute_with_busy_retry(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Atomically clears the active remote session cursor and stages the rollover
    /// preload payload for the next turn, returning the prior `remote_session_id`
    /// so the caller can delete the old remote session.
    #[tracing::instrument(skip(self, pending_preload_json))]
    pub async fn reset_thread_external_session(
        &self,
        thread_id: ThreadId,
        pending_preload_json: Option<&str>,
    ) -> anyhow::Result<Option<String>> {
        let mut tx = self.pool.begin().await?;
        let previous: Option<Option<String>> = sqlx::query_scalar(
            "SELECT remote_session_id FROM thread_external_backends WHERE thread_id = ?",
        )
        .bind(thread_id.to_string())
        .fetch_optional(&mut *tx)
        .await?;

        let now = Utc::now().timestamp();
        sqlx::query(
            "UPDATE thread_external_backends
             SET remote_session_id = NULL,
                 remote_response_id = NULL,
                 remote_choice_id = NULL,
                 continuation_token = NULL,
                 pending_preload_json = ?,
                 updated_at = ?
             WHERE thread_id = ?",
        )
        .bind(pending_preload_json)
        .bind(now)
        .bind(thread_id.to_string())
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(previous.flatten())
    }

    #[tracing::instrument(skip(self))]
    pub async fn delete_thread_external_backend(&self, thread_id: ThreadId) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM thread_external_backends WHERE thread_id = ?")
            .bind(thread_id.to_string())
            .execute_with_busy_retry(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "external_backends_tests.rs"]
mod tests;
