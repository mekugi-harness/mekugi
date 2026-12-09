//! Command-level v1 snapshot observations. Count replay selection, not successful
//! restoration or command completion; background captures are not commands.

use std::time::Duration;
use std::time::Instant;

use codex_features::Feature;
use codex_otel::SessionTelemetry;

use super::UnifiedExecRequest;
use crate::config::Config;

pub(super) struct SnapshotMetrics {
    pub(super) started_at: Instant,
    state: &'static str,
}

impl SnapshotMetrics {
    pub(super) fn start(req: &UnifiedExecRequest<'_>, config: &Config) -> Option<Self> {
        let prepared = req.prepared;
        // Executor snapshots emit at their own selection boundary. Disabled,
        // remote legacy, and non-login invocations are outside this denominator.
        if !cfg!(unix)
            || req.shell_snapshot.is_some()
            || prepared.turn_environment.environment().is_remote()
            || !config.features.enabled(Feature::ShellSnapshot)
            || !prepared.resolved.shell.is_posix_login()
            || prepared.cwd != prepared.turn_environment.selection.cwd
        {
            return None;
        }
        let state = match prepared.turn_environment.shell_snapshot.peek() {
            None => "prewarm_pending",
            Some(Some(snapshot))
                if &snapshot.shell_environment_policy
                    == prepared.turn_environment.shell_environment_policy() =>
            {
                "prewarm_ready"
            }
            Some(_) => "unavailable",
        };
        Some(Self {
            started_at: Instant::now(),
            state,
        })
    }

    pub(super) fn record(
        self,
        telemetry: &SessionTelemetry,
        wait: Duration,
        outcome: &'static str,
    ) {
        let tags = [
            ("version", "v1"),
            ("state", self.state),
            ("outcome", outcome),
        ];
        telemetry.counter("codex.shell_snapshot.command", /*inc*/ 1, &tags);
        telemetry.record_duration("codex.shell_snapshot.wait_ms", wait, &tags);
    }
}
