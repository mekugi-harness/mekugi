//! Deliver persisted alarms through normal cold resume and idle-only admission.
//! No shell, attached client, or long-lived thread runtime is needed.

use super::ThreadRequestProcessor;
use super::ThreadResumeTarget;
use crate::turn_admission::TurnAdmission;
use chrono::Utc;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadWakeupsChangedNotification;
use codex_core::StartIfIdleSubmission;
use codex_state::StateRuntime;
use codex_state::ThreadWakeup;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

impl ThreadRequestProcessor {
    pub(crate) fn start_wakeup_runner(
        self: &Arc<Self>,
        admission: TurnAdmission,
        after_restore: oneshot::Receiver<()>,
    ) -> Option<JoinHandle<()>> {
        let db = self.state_db.clone()?;
        let mut changes = db.subscribe_wakeups();
        let mut snapshots = changes.clone();
        let processor = Arc::clone(self);
        Some(tokio::spawn(async move {
            // Serialize replacement snapshots without delaying alarm delivery on clients.
            let publish = async {
                while snapshots.changed().await.is_ok() {
                    match db.next_wakeups().await {
                        Ok(next_at) => {
                            processor
                                .outgoing
                                .send_server_notification(ServerNotification::ThreadWakeupsChanged(
                                    ThreadWakeupsChangedNotification { next_at },
                                ))
                                .await
                        }
                        Err(err) => tracing::warn!(%err, "cannot publish scheduled wake-ups"),
                    }
                }
            };
            let deliver = async {
                // An interrupted turn takes precedence over a due alarm.
                let _ = after_restore.await;
                loop {
                    changes.borrow_and_update();
                    let delay = match db.next_wakeup_ms().await {
                        Ok(None) => {
                            if changes.changed().await.is_err() {
                                return;
                            }
                            continue;
                        }
                        Ok(Some(at)) => at
                            .saturating_sub(Utc::now().timestamp_millis())
                            .clamp(0, 60_000),
                        Err(err) => {
                            tracing::warn!(%err, "cannot read scheduled wake-ups");
                            30_000
                        }
                    };
                    if delay > 0 {
                        // Recheck wall time after suspend or clock adjustments.
                        tokio::select! {
                            _ = changes.changed() => {}
                            _ = tokio::time::sleep(Duration::from_millis(delay as u64)) => {}
                        }
                        continue;
                    }
                    let Ok(_permit) = admission.admit() else {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    };
                    if let Err(err) = processor
                        .deliver_next_wakeup(&db, Utc::now().timestamp_millis())
                        .await
                    {
                        tracing::warn!(%err, "cannot dispatch scheduled wake-up");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            };
            tokio::select! {
                _ = publish => {}
                _ = deliver => {}
            }
        }))
    }

    #[tracing::instrument(skip(self, db))]
    async fn deliver_next_wakeup(&self, db: &StateRuntime, now: i64) -> anyhow::Result<()> {
        let Some(alarm) = db.claim_wakeup(now).await? else {
            return Ok(());
        };
        let retry = match self.wake_thread(&alarm).await {
            Ok(StartIfIdleSubmission::Started { .. }) => return Ok(()),
            Ok(StartIfIdleSubmission::NotSubmitted { .. }) => now + 5_000,
            Err(err) => {
                tracing::warn!(%err, thread_id = %alarm.thread_id, "scheduled wake-up deferred");
                now + 60_000
            }
        };
        db.defer_wakeup(&alarm, retry).await
    }

    #[tracing::instrument(skip_all, fields(thread_id = %alarm.thread_id))]
    async fn wake_thread(&self, alarm: &ThreadWakeup) -> anyhow::Result<StartIfIdleSubmission> {
        let id = alarm.thread_id;
        if self.thread_manager.get_thread(id).await.is_err() {
            self.thread_resume(
                ThreadResumeTarget::DaemonRecovery(None),
                ThreadResumeParams {
                    thread_id: id.to_string(),
                    exclude_turns: true,
                    ..Default::default()
                },
                None,
                None,
                Default::default(),
            )
            .await
            .map_err(|err| anyhow::anyhow!(err.message))?;
        }
        let thread = self.thread_manager.get_thread(id).await?;
        Ok(thread.start_scheduled_wakeup(alarm.clone()).await?)
    }
}

#[cfg(test)]
#[path = "wakeups_tests.rs"]
mod tests;
