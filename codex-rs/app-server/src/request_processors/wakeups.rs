//! Resume the waiting call or use normal cold resume and idle-only admission.
//! No shell, attached client, or long-lived thread runtime is needed.

use super::ThreadRequestProcessor;
use super::ThreadResumeTarget;
use crate::turn_admission::TurnAdmission;
use chrono::Utc;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadWakeupsChangedNotification;
use codex_protocol::ThreadId;
use codex_state::StateRuntime;
use codex_state::ThreadWakeup;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::sync::watch;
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
            // One speculative resume at a time. Never hold up the deadline loop
            // if another thread schedules an earlier alarm during cold startup.
            // Stay within half the idle lifetime. Never pin a thread to prepare it.
            let lead = (processor.config.thread_unload_delay / 2).min(Duration::from_secs(30));
            let lead_ms = lead.as_millis() as i64;
            let (upcoming, mut hints) = watch::channel(None);
            let prepare = async {
                while hints.changed().await.is_ok() {
                    let Some(at) = *hints.borrow_and_update() else {
                        continue;
                    };
                    let Ok(Some(id)) = db.wakeup_thread_to_prepare(at).await else {
                        continue;
                    };
                    let Ok(_permit) = admission.admit() else {
                        continue;
                    };
                    if let Err(err) = processor.restore_wakeup_thread(id).await {
                        tracing::debug!(%err, %id, "will retry cold resume at wake-up");
                    }
                }
            };
            let deliver = async {
                // An interrupted turn takes precedence over a due alarm.
                let _ = after_restore.await;
                loop {
                    changes.borrow_and_update();
                    let at = match db.next_wakeup_ms().await {
                        Ok(None) => {
                            if changes.changed().await.is_err() {
                                return;
                            }
                            continue;
                        }
                        Ok(Some(at)) => at,
                        Err(err) => {
                            tracing::warn!(%err, "cannot read scheduled wake-ups");
                            tokio::select! {
                                _ = changes.changed() => {}
                                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            }
                            continue;
                        }
                    };
                    let remaining = at.saturating_sub(Utc::now().timestamp_millis());
                    if remaining > 0 {
                        let delay = if remaining > lead_ms {
                            // Recheck wall time after suspend or clock adjustments.
                            (remaining - lead_ms).min(60_000)
                        } else {
                            if *upcoming.borrow() != Some(at) {
                                upcoming.send_replace(Some(at));
                            }
                            remaining
                        };
                        tokio::select! {
                            _ = changes.changed() => continue,
                            _ = tokio::time::sleep(Duration::from_millis(delay as u64)) => {}
                        }
                        // The claim itself checks readiness. Don't queue another
                        // database read on the deadline's critical path.
                        if Utc::now().timestamp_millis() < at {
                            continue;
                        }
                    }
                    if let Err(err) = processor
                        .deliver_next_wakeup(&db, Utc::now().timestamp_millis(), &admission)
                        .await
                    {
                        tracing::warn!(%err, "cannot dispatch scheduled wake-up");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            };
            tokio::select! {
                _ = publish => {}
                _ = prepare => {}
                _ = deliver => {}
            }
        }))
    }

    #[tracing::instrument(skip(self, db, admission))]
    async fn deliver_next_wakeup(
        &self,
        db: &StateRuntime,
        now: i64,
        admission: &TurnAdmission,
    ) -> anyhow::Result<()> {
        let Some(alarm) = db.claim_wakeup(now).await? else {
            return Ok(());
        };
        let retry = match self.wake_thread(&alarm, admission).await {
            Ok(true) => return Ok(()),
            Ok(false) => now + 5_000,
            Err(err) => {
                tracing::warn!(%err, thread_id = %alarm.thread_id, "scheduled wake-up deferred");
                now + 60_000
            }
        };
        db.defer_wakeup(&alarm, retry).await
    }

    #[tracing::instrument(skip(self))]
    async fn restore_wakeup_thread(&self, id: ThreadId) -> anyhow::Result<()> {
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
        Ok(())
    }

    #[tracing::instrument(skip_all, fields(thread_id = %alarm.thread_id))]
    async fn wake_thread(
        &self,
        alarm: &ThreadWakeup,
        admission: &TurnAdmission,
    ) -> anyhow::Result<bool> {
        // Drain waits for active turns. Finishing an existing call must not
        // require permission to start another turn.
        if let Ok(thread) = self.thread_manager.get_thread(alarm.thread_id).await
            && thread.resume_waiting_wakeup(alarm).await
        {
            return Ok(true);
        }
        let Ok(_permit) = admission.admit() else {
            return Ok(false);
        };
        self.restore_wakeup_thread(alarm.thread_id).await?;
        let thread = self.thread_manager.get_thread(alarm.thread_id).await?;
        Ok(matches!(
            thread.start_scheduled_wakeup(alarm.clone()).await?,
            codex_core::StartIfIdleSubmission::Started { .. }
        ))
    }
}

#[cfg(test)]
#[path = "wakeups_tests.rs"]
mod tests;
