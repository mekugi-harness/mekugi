//! Durable one-shot alarms. Only the managed daemon subscribes. The watch is
//! just a deadline invalidation hint; SQLite owns all outstanding work.

use super::StateRuntime;
use crate::sqlite::SqliteWriteQueryExt;
use codex_protocol::ThreadId;
use sqlx::Row;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadWakeup {
    pub id: String,
    pub thread_id: ThreadId,
    pub due_ms: i64,
    pub reason: Option<String>,
    pub scope: String,
    ready_ms: i64,
}

impl StateRuntime {
    pub fn subscribe_wakeups(&self) -> tokio::sync::watch::Receiver<()> {
        self.wakeup_changes.subscribe()
    }

    pub fn wakeups_enabled(&self) -> bool {
        self.wakeup_changes.receiver_count() != 0
    }

    #[tracing::instrument(skip(self, reason, scope))]
    pub async fn schedule_wakeup(
        &self,
        thread_id: ThreadId,
        due_ms: i64,
        reason: Option<&str>,
        scope: &str,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(self.wakeups_enabled(), "no managed wake-up runner");
        let id = Uuid::new_v4().to_string();
        let inserted = sqlx::query(
            "INSERT INTO thread_wakeups(id, thread_id, due_ms, ready_ms, reason, scope)
             SELECT ?, id, ?, ?, ?, ? FROM threads WHERE id=? AND archived=0
             AND (SELECT COUNT(*) FROM thread_wakeups WHERE thread_id=threads.id) < 32",
        )
        .bind(&id)
        .bind(due_ms)
        .bind(due_ms)
        .bind(reason)
        .bind(scope)
        .bind(thread_id.to_string())
        .execute_with_busy_retry(&self.pool)
        .await?;
        anyhow::ensure!(
            inserted.rows_affected() == 1,
            "thread unavailable or 32 alarms pending"
        );
        self.refresh_wakeups();
        Ok(id)
    }

    pub fn refresh_wakeups(&self) {
        self.wakeup_changes.send_replace(());
    }

    #[tracing::instrument(skip(self))]
    pub async fn next_wakeups(&self) -> anyhow::Result<std::collections::HashMap<String, i64>> {
        let rows = sqlx::query_as::<_, (String, i64)>(
            "SELECT thread_id, (MIN(due_ms) + 999) / 1000 FROM thread_wakeups GROUP BY thread_id",
        )
        .fetch_all(self.pool.as_ref())
        .await?;
        Ok(rows.into_iter().collect())
    }

    pub async fn next_wakeup_ms(&self) -> anyhow::Result<Option<i64>> {
        Ok(
            sqlx::query_scalar("SELECT MIN(ready_ms) FROM thread_wakeups")
                .fetch_one(self.pool.as_ref())
                .await?,
        )
    }

    /// Preparation is only for a future first attempt, never a lease or retry.
    /// Recheck the hint because the original alarm may have been cancelled.
    #[tracing::instrument(skip(self))]
    pub async fn wakeup_thread_to_prepare(&self, at_ms: i64) -> anyhow::Result<Option<ThreadId>> {
        let id: Option<String> = sqlx::query_scalar(
            "SELECT thread_id FROM thread_wakeups
             WHERE ready_ms=? AND due_ms=ready_ms
             AND ready_ms > round(unixepoch('subsec') * 1000) LIMIT 1",
        )
        .bind(at_ms)
        .fetch_optional(self.pool.as_ref())
        .await?;
        Ok(id.as_deref().map(ThreadId::from_string).transpose()?)
    }

    /// A lease prevents competing daemons from delivering the same alarm.
    /// Interrupted preparation becomes eligible again without a shutdown hook.
    #[tracing::instrument(skip(self))]
    pub async fn claim_wakeup(&self, now_ms: i64) -> anyhow::Result<Option<ThreadWakeup>> {
        let row = sqlx::query(
            "UPDATE thread_wakeups SET ready_ms=?
             WHERE id=(SELECT id FROM thread_wakeups WHERE ready_ms<=? ORDER BY ready_ms LIMIT 1)
             RETURNING id, thread_id, due_ms, ready_ms, reason, scope",
        )
        .bind(now_ms + 120_000)
        .bind(now_ms)
        .fetch_optional_write(&self.pool)
        .await?;
        row.map(|row| {
            Ok(ThreadWakeup {
                id: row.try_get("id")?,
                thread_id: ThreadId::from_string(row.try_get("thread_id")?)?,
                due_ms: row.try_get("due_ms")?,
                reason: row.try_get("reason")?,
                scope: row.try_get("scope")?,
                ready_ms: row.try_get("ready_ms")?,
            })
        })
        .transpose()
    }

    /// Consume at task admission, not after dispatch. SQLite orders this
    /// transition with archival and competing claims. Check time in the
    /// statement so a busy writer cannot admit an expired lease.
    #[tracing::instrument(skip_all, fields(alarm_id = %alarm.id))]
    pub async fn admit_wakeup(&self, alarm: &ThreadWakeup) -> anyhow::Result<bool> {
        let result = sqlx::query(
            "DELETE FROM thread_wakeups
             WHERE id=? AND thread_id=? AND ready_ms=?
             AND ready_ms > round(unixepoch('subsec') * 1000)",
        )
        .bind(&alarm.id)
        .bind(alarm.thread_id.to_string())
        .bind(alarm.ready_ms)
        .execute_with_busy_retry(&self.pool)
        .await?;
        let admitted = result.rows_affected() == 1;
        if admitted {
            self.refresh_wakeups();
        }
        Ok(admitted)
    }

    /// Only the current owner can defer a failed attempt. A late reply
    /// cannot resurrect a consumed alarm or move another runner's lease.
    #[tracing::instrument(skip(self, alarm))]
    pub async fn defer_wakeup(&self, alarm: &ThreadWakeup, retry_ms: i64) -> anyhow::Result<()> {
        sqlx::query("UPDATE thread_wakeups SET ready_ms=? WHERE id=? AND ready_ms=?")
            .bind(retry_ms)
            .bind(&alarm.id)
            .bind(alarm.ready_ms)
            .execute_with_busy_retry(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "wakeups_tests.rs"]
mod tests;
