//! A project move changes both the current turn's next step and the saved thread.
use super::session::Session;
use super::session::SessionSettingsUpdate;
use super::step_context::StepContext;
use super::thread_settings;
use crate::environment_selection::validate_environment_ids_and_cwds;
use crate::unified_exec::shell_evidence::ShellEvidenceRoots;
use codex_change_history::ChangeHistoryStore;
use codex_protocol::items::ProjectSwitchItem;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EnvironmentConfigState;
use codex_protocol::protocol::TurnEnvironmentSelections;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use std::sync::Arc;

struct ProjectSwitched;

impl StepContext {
    pub(crate) fn project_switched(&self) -> bool {
        self.extension_data.get::<ProjectSwitched>().is_some()
    }
}

impl Session {
    #[expect(
        clippy::await_holding_invalid_type,
        reason = "publish the thread and turn environments together under the active-turn lock"
    )]
    #[tracing::instrument(skip_all)]
    pub(crate) async fn switch_project(
        &self,
        step: &StepContext,
        call_id: String,
        path: String,
    ) -> Result<AbsolutePathBuf, String> {
        let current = step
            .environments
            .single_local_environment()
            .ok_or("Switching requires one local environment.")?;
        let path = AbsolutePathBuf::from_absolute_path(path)
            .map_err(|_| "Expected an absolute project directory.")?;
        let manager = &self.services.unified_exec_manager;
        if self.services.code_mode_service.has_active_cells() || manager.has_pending_commands() {
            return Err(
                "Finish pending cells and shell commands before switching projects.".into(),
            );
        }

        let history = self.change_history_dir().to_owned();
        let thread_id = self.thread_id.to_string();
        let cwd = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let cwd = std::fs::canonicalize(&path)?;
            anyhow::ensure!(
                cwd.is_dir() && cwd.to_str().is_some(),
                "Expected a project directory."
            );
            let store = ChangeHistoryStore::open(history)?;
            anyhow::ensure!(
                !store.has_workspace_change(&thread_id)?,
                "Cannot switch projects after a recorded workspace change."
            );
            Ok(AbsolutePathBuf::from_absolute_path(cwd)?)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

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
        next.cwd = PathUri::from_abs_path(&cwd);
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
        let to = next.cwd.clone();
        let selections = vec![next];
        let roots = ShellEvidenceRoots::discover(selections.clone(), self.session_id()).await;
        let update = SessionSettingsUpdate {
            environments: Some(TurnEnvironmentSelections::new(cwd.clone(), selections)),
            ..Default::default()
        };

        let _permit = thread_settings::acquire_persistence_lock(self).await;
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
            manager.shell_roots.store(Arc::new(roots));
            step.extension_data.insert(ProjectSwitched);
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
        if from != to {
            let item = TurnItem::ProjectSwitch(ProjectSwitchItem {
                id: call_id,
                from,
                to,
            });
            self.emit_turn_item_started(&step.turn, &item).await;
            self.emit_turn_item_completed(&step.turn, item).await;
        }
        self.flush_rollout()
            .await
            .map_err(|err| format!("Project changed but failed to flush settings: {err}"))?;
        Ok(cwd)
    }
}
