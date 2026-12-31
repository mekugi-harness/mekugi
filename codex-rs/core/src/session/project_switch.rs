//! Apply a successful cell's cwd request when draining its live step output.
use super::session::Session;
use super::session::SessionSettingsUpdate;
use super::step_context::StepContext;
use super::thread_settings;
use crate::environment_selection::validate_environment_ids_and_cwds;
use codex_protocol::items::ProjectSwitchItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::{FunctionCallOutputBody, FunctionCallOutputContentItem, ResponseItem};
use codex_protocol::protocol::EnvironmentConfigState;
use codex_protocol::protocol::TurnEnvironmentSelections;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use std::sync::Arc;

#[derive(Default)]
struct CwdPublication(tokio::sync::Mutex<()>);

impl super::turn_context::TurnContext {
    /// Once the active task is taken for cancellation it cannot commit a
    /// new move. Let a move that won that race finish publishing first.
    pub(crate) async fn finish_cwd_publication(&self) {
        if let Some(publication) = self.extension_data.get::<CwdPublication>() {
            drop(publication.0.lock().await);
        }
    }
}

struct PendingCd {
    call_id: String,
    path: String,
}

impl StepContext {
    pub(crate) fn request_cd(&self, call_id: &str, response: &codex_code_mode::RuntimeResponse) {
        if let codex_code_mode::RuntimeResponse::Result {
            requested_cwd: Some(path),
            error_text: None,
            ..
        } = response
        {
            self.extension_data.insert(PendingCd {
                call_id: call_id.into(),
                path: path.clone(),
            });
        }
    }

    pub(crate) fn cd_pending(&self) -> bool {
        self.extension_data.get::<PendingCd>().is_some()
    }
}

impl Session {
    /// Drain committed changes only on a live step using the new thread settings.
    #[tracing::instrument(skip_all)]
    pub(super) async fn deliver_cwd_changes(self: &Arc<Self>, step: &StepContext) -> bool {
        loop {
            let change = {
                let state = self.state.lock().await;
                let Some(change) = state.pending_cwd_changes.front() else {
                    return false;
                };
                if step.environments.local_environment_cwd().as_ref()
                    != Some(state.session_configuration.cwd())
                {
                    return false;
                }
                change.clone()
            };
            // As for SessionStart, preserve progress through a forced task abort.
            let should_stop = crate::hook_runtime::run_cwd_changed_hooks(self, step, change).await;
            self.state.lock().await.pending_cwd_changes.pop_front();
            if should_stop {
                return true;
            }
        }
    }

    // The tool task may be aborted on cancellation. Publish only when the turn
    // itself drains the matching result, outside that task's cancellation race.
    #[tracing::instrument(skip_all)]
    pub(super) async fn apply_cd(&self, step: &StepContext, item: &mut ResponseItem) {
        let Some(request) = step.extension_data.get::<PendingCd>() else {
            return;
        };
        let (ResponseItem::CustomToolCallOutput {
            call_id, output, ..
        }
        | ResponseItem::FunctionCallOutput {
            call_id: Some(call_id),
            output,
            ..
        }) = item
        else {
            return;
        };
        // Aborts and dispatch errors retain the call ID but not success.
        if *call_id != request.call_id || output.success != Some(true) {
            return;
        }
        let text = match self
            .change_cwd(step, call_id.clone(), request.path.clone())
            .await
        {
            Ok(cwd) => format!("cwd: {}", cwd.display()),
            Err(error) => {
                output.success = Some(false);
                format!("cd: {error}")
            }
        };
        match &mut output.body {
            FunctionCallOutputBody::Text(s) => {
                s.push('\n');
                s.push_str(&text);
            }
            FunctionCallOutputBody::ContentItems(items) => {
                items.push(FunctionCallOutputContentItem::InputText { text })
            }
        }
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "publish the thread and turn environments together under the active-turn lock"
    )]
    #[tracing::instrument(skip_all)]
    async fn change_cwd(
        &self,
        step: &StepContext,
        call_id: String,
        path: String,
    ) -> Result<AbsolutePathBuf, String> {
        let current = step
            .environments
            .single_local_environment()
            .ok_or("Switching requires one local environment.")?;
        let base = current.cwd().to_abs_path().map_err(|err| err.to_string())?;
        let dest = tokio::task::spawn_blocking(move || {
            codex_tools::code_mode_mcp_contract::resolve_cd(base.as_path(), &path)
        })
        .await
        .map_err(|e| e.to_string())??;
        let cwd = AbsolutePathBuf::from_absolute_path(dest).map_err(|e| e.to_string())?;
        let to = PathUri::from_abs_path(&cwd);
        if current.cwd() == &to {
            return Ok(cwd);
        }
        let manager = &self.services.unified_exec_manager;
        if self.services.code_mode_service.has_active_cells() || manager.has_pending_commands() {
            return Err("Finish pending cells and shell commands before cd.".into());
        }

        let environments = &self.services.turn_environments;
        let previous = environments.selections();
        let [selected] = previous.as_slice() else {
            return Err("Expected one selected environment.".into());
        };
        if !selected.has_same_workspace(&current.selection())
            || selected.config != EnvironmentConfigState::FromThread
        {
            return Err("Cannot replace a changed or externally configured environment.".into());
        }
        let mut next = selected.clone();
        next.cwd = to.clone();
        let mut seen_cwd = false;
        next.workspace_roots.retain_mut(|root| {
            if *root == selected.cwd {
                *root = next.cwd.clone();
            }
            *root != next.cwd || !std::mem::replace(&mut seen_cwd, true)
        });
        validate_environment_ids_and_cwds(
            &environments.environment_manager(),
            [(next.environment_id.as_str(), &next.cwd)],
        )
        .map_err(|err| err.to_string())?;
        let from = selected.cwd.clone();
        let selections = vec![next];
        let update = SessionSettingsUpdate {
            environments: Some(TurnEnvironmentSelections::new(cwd.clone(), selections)),
            ..Default::default()
        };

        let _permit = thread_settings::acquire_persistence_lock(self).await;
        let publication = step
            .turn
            .extension_data
            .get_or_init(CwdPublication::default);
        let _publishing = publication.0.lock().await;
        let snapshot = {
            // Same lock order as step capture: a reader sees both environments
            // before the switch or both afterwards, never a half-applied move.
            let active = self.active_turn.lock().await;
            if !active
                .as_ref()
                .and_then(|turn| turn.task.as_ref())
                .is_some_and(|task| {
                    Arc::ptr_eq(&task.turn_context, &step.turn)
                        && !task.cancellation_token.is_cancelled()
                })
                || environments.selections() != previous
            {
                return Err("Turn or project changed while switching.".into());
            }
            let commit = self
                .update_settings_if(update, |old, proposed| {
                    old.environments == previous
                        && self
                            .validate_active_step_settings(
                                &step.turn,
                                &step.turn.next_step_settings.load(),
                                proposed,
                                &proposed.environments,
                            )
                            .is_ok()
                })
                .await
                .map_err(|err| err.to_string())?
                .ok_or("Project no longer matches the active thread settings.")?;
            environments.update_selections(&commit.configuration.environments);
            commit.snapshot
        };
        // Publish the same project sources the next step will use, not the
        // previous step's cache. A failed refresh clears stale sources and
        // must not prevent persisting the already committed directory.
        let (loaded, mut warnings) = self
            .services
            .agents_md_manager
            .refresh(&step.turn.config, &environments.snapshot().await)
            .await;
        if let Err(err) = loaded {
            warnings.push(format!("Could not load project instructions: {err}"));
        }
        thread_settings::emit_applied(self, step.turn.sub_id.clone(), snapshot).await;
        self.emit_instruction_warnings(warnings).await;
        let item = TurnItem::ProjectSwitch(ProjectSwitchItem {
            id: call_id,
            from,
            to,
        });
        self.emit_turn_item_started(&step.turn, &item).await;
        self.emit_turn_item_completed(&step.turn, item).await;
        self.flush_rollout()
            .await
            .map_err(|err| format!("Project changed but failed to flush settings: {err}"))?;
        self.services.code_mode_service.reset_cd_nudge_streak();
        Ok(cwd)
    }
}
