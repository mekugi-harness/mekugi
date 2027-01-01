//! Provider affinity and opaque continuation state. This is not a transcript.
use super::StateRuntime;
use crate::sqlite::SqliteWriteQueryExt;
use codex_protocol::ThreadId;

#[derive(Clone, PartialEq, Eq)]
pub struct ExternalBackend {
    pub account_id: String,
    pub workspace_context: bool,
    pub mode: String,
    pub cursor: Option<String>,
}

impl StateRuntime {
    #[tracing::instrument(skip(self))]
    pub async fn external_backend(&self, id: ThreadId) -> anyhow::Result<Option<ExternalBackend>> {
        let row = sqlx::query_as::<_, (String, bool, String, Option<String>)>(
            "SELECT account_id, workspace_context, mode, cursor FROM thread_external_backends WHERE thread_id=?",
        )
        .bind(id.to_string())
        .fetch_optional(self.pool.as_ref())
        .await?;
        Ok(row.map(
            |(account_id, workspace_context, mode, cursor)| ExternalBackend {
                account_id,
                workspace_context,
                mode,
                cursor,
            },
        ))
    }

    #[tracing::instrument(skip(self, binding))]
    pub async fn bind_external_backend(
        &self,
        id: ThreadId,
        binding: &ExternalBackend,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO thread_external_backends(thread_id,account_id,workspace_context,mode)
             VALUES (?,?,?,?) ON CONFLICT(thread_id) DO NOTHING",
        )
        .bind(id.to_string())
        .bind(&binding.account_id)
        .bind(binding.workspace_context)
        .bind(&binding.mode)
        .execute_with_busy_retry(&self.pool)
        .await?;
        Ok(())
    }

    /// A late response cannot advance a different or already rolled-over conversation.
    #[tracing::instrument(skip(self, binding, cursor))]
    pub async fn update_external_cursor(
        &self,
        id: ThreadId,
        binding: &ExternalBackend,
        cursor: Option<&str>,
    ) -> anyhow::Result<()> {
        let updated = sqlx::query(
            "UPDATE thread_external_backends SET cursor=? WHERE thread_id=? AND account_id=? AND cursor IS ?",
        )
        .bind(cursor)
        .bind(id.to_string())
        .bind(&binding.account_id)
        .bind(&binding.cursor)
        .execute_with_busy_retry(&self.pool)
        .await?;
        anyhow::ensure!(updated.rows_affected() == 1, "provider binding changed");
        Ok(())
    }
}
