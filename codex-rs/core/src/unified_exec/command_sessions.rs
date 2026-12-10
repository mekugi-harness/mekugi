//! Read-only snapshots of retained command sessions, including uncollected exits.
//! Handles stay private until their initial exec_command collection finishes.

use super::UnifiedExecProcessManager;
use crate::context::InternalContextSource;
use crate::context::InternalModelContextFragment;
use crate::context::world_state::CommandSession;
use crate::context::world_state::CommandSessionStatus;
use crate::context::world_state::CommandSessionsState;
use codex_utils_string::truncate_middle_with_marker;
use serde_json::json;
use std::sync::atomic::Ordering;

pub(crate) async fn command_sessions_state(
    manager: &UnifiedExecProcessManager,
) -> CommandSessionsState {
    let store = manager.process_store.lock().await;
    CommandSessionsState::new(
        store
            .processes
            .values()
            .filter(|entry| !entry.initial_exec_command_active.load(Ordering::Acquire))
            .map(|entry| CommandSession {
                session_id: entry.process_id,
                status: if entry.process.has_exited() {
                    CommandSessionStatus::Exited
                } else {
                    CommandSessionStatus::Running
                },
                in_use: entry.process.interaction_lock().try_lock_owned().is_err(),
            }),
    )
}

impl UnifiedExecProcessManager {
    /// Capture only published, live handles for this thread. Unlike the optional
    /// lifecycle updates, command text and paths are untrusted, user-role data.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) async fn shell_sessions_at_reset(&self) -> Option<InternalModelContextFragment> {
        let shells = {
            let store = self.process_store.lock().await;
            let mut live = store
                .processes
                .values()
                .filter(|entry| {
                    !entry.initial_exec_command_active.load(Ordering::Acquire)
                        && !entry.process.has_exited()
                })
                .collect::<Vec<_>>();
            if live.is_empty() {
                return None;
            }
            live.sort_unstable_by_key(|entry| entry.process_id);
            // Keep every handle and bound the retained command/path text across
            // all rows, rather than letting one long command fill the window.
            let field_bytes = 4096 / (2 * live.len());
            live.into_iter().map(|entry| json!({
                "session_id": entry.process_id,
                "command": truncate_middle_with_marker(&entry.hook_command, field_bytes, "…"),
                "cwd": truncate_middle_with_marker(
                    &entry.cwd.inferred_native_path_string(), field_bytes, "…"
                ),
            })).collect::<Vec<_>>()
        };
        // JSON quoting keeps newlines inside their fields. Escape '<' as a JSON
        // code point as well so a shell string cannot close a context marker.
        let body = json!({"active_shell_sessions_at_reset": shells})
            .to_string()
            .replace('<', "\\u003c");
        Some(InternalModelContextFragment::new(
            InternalContextSource::from_static("command_sessions"),
            format!("<world_state>\n{body}\n</world_state>"),
        ))
    }
}
