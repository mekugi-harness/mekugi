//! Adapters from immutable change-history endpoints to the task domain.
use crate::ChangeHistoryStore;
use crate::ChangeScope;
use crate::FileEvidence;
use crate::FileState;
use crate::task_ledger::{Task, parse};
use std::path::Path;

impl ChangeHistoryStore {
    /// Parse an observed staged or retained ledger, never its live pathname.
    pub fn task_endpoint(
        &self,
        observation: &str,
        state: &FileState,
    ) -> Result<Option<Task>, String> {
        if matches!(state, FileState::Missing) {
            return Ok(None);
        }
        if !state.is_regular() {
            return Err("No verified regular task-file endpoint".to_owned());
        }
        let Some((_, len, _)) = state.blob() else {
            return Err("Task-file data was not retained".to_owned());
        };
        if len > 512 * 1024 {
            return Err(
                "Task file is too large for an inline preview; inspect its edit".to_owned(),
            );
        }
        let mut bytes = Vec::new();
        self.copy_endpoint(observation, state, &mut bytes)
            .map_err(|err| err.to_string())?;
        parse(&bytes).map(Some)
    }

    /// Find the last valid retained state for a malformed later version.
    pub fn last_valid_task(
        &self,
        observation: &str,
        file: &FileEvidence,
    ) -> Result<Option<Task>, String> {
        if let Ok(Some(task)) = self.task_endpoint(observation, &file.before) {
            return Ok(Some(task));
        }
        for entry in self
            .list_entries()
            .map_err(|err| err.to_string())?
            .into_iter()
            .rev()
            .filter(|entry| {
                entry
                    .file_paths
                    .iter()
                    .any(|path| Path::new(path).file_name() == file.abs_path.file_name())
            })
        {
            let record = self.get_record(&entry.id).map_err(|err| err.to_string())?;
            let Some(prior) = record.files.iter().find(|prior| {
                prior.scope == ChangeScope::TaskLedger && prior.abs_path == file.abs_path
            }) else {
                continue;
            };
            if let Ok(Some(task)) = self.task_endpoint(entry.id.as_str(), &prior.after) {
                return Ok(Some(task));
            }
        }
        Ok(None)
    }
}
