//! Session-local source recovery shared by the native and MCP exec handlers.
//! Only the host knows whether the script reached an effect. Only the client
//! has the original source and can apply the current turn's limits and tools.

mod diff;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use sha2::Digest;
use sha2::Sha256;
use tokio_util::sync::CancellationToken;

use crate::CellId;
use crate::CodeModeSession;
use crate::CodeModeSessionDelegate;
use crate::ExecuteRequest;
use crate::MAX_RECOVERY_BYTES;
use crate::ParsedExecSource;
use crate::RuntimeResponse;
use crate::StartedCell;
use crate::ToolDefinition;
use crate::is_recovery_candidate;

const MAX_TARGETS: usize = 4;
static NEXT_RECOVERY_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub struct ExecRecovery<Workspace = ()>(Mutex<State<Workspace>>);

#[derive(Default)]
struct State<Workspace> {
    epoch: u64,
    workspace: Workspace,
    sources: VecDeque<CellSource>,
    consumed: VecDeque<(Repair, String)>,
}

impl<W: Default + PartialEq> State<W> {
    fn switch_workspace(&mut self, workspace: W) -> bool {
        if self.workspace == workspace {
            return false;
        }
        self.reset(workspace);
        true
    }

    fn reset(&mut self, workspace: W) {
        *self = Self {
            epoch: self.epoch + 1,
            workspace,
            ..Default::default()
        };
    }

    fn take_pending(&mut self, cell: &CellId) -> Option<CellSource> {
        let index = self
            .sources
            .iter()
            .position(|s| s.cell == *cell && s.target.is_none())?;
        self.sources.remove(index)
    }

    fn remember(&mut self, source: CellSource) {
        self.sources.push_back(source);
        while self.sources.len() > MAX_TARGETS
            || self
                .sources
                .iter()
                .map(|s| s.args.code.len())
                .sum::<usize>()
                > MAX_RECOVERY_BYTES
        {
            self.sources.pop_front();
        }
    }
}

struct CellSource {
    cell: CellId,
    // A yielded script is not a target until a wait observes an eligible failure.
    target: Option<String>,
    args: ParsedExecSource,
    workdir: Option<PathBuf>,
}

/// Identity before option inheritance, without retaining the entire diff.
#[derive(PartialEq)]
struct Repair {
    target: String,
    diff: [u8; 32],
    yield_time_ms: Option<u64>,
    max_output_tokens: Option<usize>,
    workdir: Option<PathBuf>,
}

pub enum ExecPlan {
    Execute(ExecAttempt),
    Duplicate(String),
}

pub struct ExecAttempt {
    pub args: ParsedExecSource,
    /// MCP may select a per-call directory independent of the session default.
    pub workdir: Option<PathBuf>,
    call_id: String,
    original: Option<CellId>,
    epoch: u64,
}

impl ExecRecovery {
    /// MCP switches invalidate the ring explicitly under the project lock.
    pub fn prepare(
        &self,
        args: ParsedExecSource,
        call_id: &str,
        workdir: Option<PathBuf>,
    ) -> Result<ExecPlan, String> {
        self.prepare_in(args, call_id, workdir, || ())
    }
}

impl<W: Default + PartialEq> ExecRecovery<W> {
    fn state(&self) -> MutexGuard<'_, State<W>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn clear(&self) {
        self.state().reset(W::default());
    }

    /// Resolve and consume atomically. A rejected patch changes nothing, and
    /// a cancelled dispatch never makes a possibly executed edit retryable.
    pub fn prepare_in(
        &self,
        mut args: ParsedExecSource,
        call_id: &str,
        mut workdir: Option<PathBuf>,
        workspace: impl FnOnce() -> W,
    ) -> Result<ExecPlan, String> {
        let workspace =
            (args.recover.is_some() || is_recovery_candidate(&args.code)).then(workspace);
        let mut state = self.state();
        if let Some(workspace) = workspace {
            state.switch_workspace(workspace);
        }
        let mut original = None;
        if let Some(target) = &args.recover {
            let repair = Repair {
                target: target.clone(),
                diff: Sha256::digest(&args.code).into(),
                yield_time_ms: args.yield_time_ms,
                max_output_tokens: args.max_output_tokens,
                workdir: workdir.clone(),
            };
            if let Some((used, handle)) = state.consumed.iter().find(|(r, _)| r.target == *target) {
                return if *used == repair {
                    Ok(ExecPlan::Duplicate(handle.clone()))
                } else {
                    Err("recovery target already consumed by another edit".into())
                };
            }
            let index = state
                .sources
                .iter()
                .position(|s| s.target.as_ref() == Some(target))
                .ok_or("unknown or expired recovery target")?;
            let amended = diff::apply(&state.sources[index].args.code, &args.code)?;
            let prior = state
                .sources
                .remove(index)
                .ok_or("expired recovery target")?;
            if state.consumed.len() == MAX_TARGETS {
                state.consumed.pop_front();
            }
            state
                .consumed
                .push_back((repair, format!("call {call_id}")));
            args.code = amended;
            args.yield_time_ms = args.yield_time_ms.or(prior.args.yield_time_ms);
            args.max_output_tokens = args.max_output_tokens.or(prior.args.max_output_tokens);
            workdir = workdir.or(prior.workdir);
            original = Some(prior.cell);
        }
        Ok(ExecPlan::Execute(ExecAttempt {
            args,
            workdir,
            call_id: call_id.to_owned(),
            original,
            epoch: state.epoch,
        }))
    }

    #[tracing::instrument(skip_all)]
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &self,
        session: &dyn CodeModeSession,
        attempt: &mut ExecAttempt,
        trace_source: bool,
        enabled_tools: Vec<ToolDefinition>,
        fs_pauses_cell_deadline: bool,
        delegate: Arc<dyn CodeModeSessionDelegate>,
        preempt: Option<CancellationToken>,
    ) -> Result<StartedCell, String> {
        let request = ExecuteRequest {
            tool_call_id: attempt.call_id.clone(),
            enabled_tools,
            // Core traces the executed body. MCP only needs a copy for possible retries.
            source: if trace_source || is_recovery_candidate(&attempt.args.code) {
                attempt.args.code.clone()
            } else {
                std::mem::take(&mut attempt.args.code)
            },
            yield_time_ms: attempt.args.yield_time_ms,
            max_output_tokens: attempt.args.max_output_tokens,
            fs_pauses_cell_deadline,
        };
        if attempt.original.is_some() && self.state().epoch != attempt.epoch {
            return Err("expired recovery target".into());
        }
        let started = session
            .execute_on(attempt.original.as_ref(), request, delegate, preempt)
            .await?;
        if let Some(target) = &attempt.args.recover
            && let Some((_, handle)) = self
                .state()
                .consumed
                .iter_mut()
                .find(|(r, _)| r.target == *target)
        {
            *handle = format!("cell ID {}", started.cell_id);
        }
        Ok(started)
    }

    /// Observe the initial response (Some) or a later wait (None). Append
    /// the returned line after budgeting the output, not inside the error.
    pub fn observe(
        &self,
        initial: Option<ExecAttempt>,
        response: &RuntimeResponse,
        workspace: impl FnOnce() -> W,
    ) -> Option<String> {
        let (cell, failed) = match response {
            RuntimeResponse::Yielded { cell_id, .. } => {
                if !is_recovery_candidate(&initial.as_ref()?.args.code) {
                    return None;
                }
                (cell_id, false)
            }
            RuntimeResponse::Result {
                cell_id,
                can_recover: true,
                error_text: Some(_),
                ..
            } => (cell_id, true),
            RuntimeResponse::Terminated { cell_id, .. }
            | RuntimeResponse::Result { cell_id, .. } => {
                if initial.is_none() {
                    drop(self.state().take_pending(cell_id));
                }
                return None;
            }
        };

        let mut state = self.state();
        let mut source = match initial {
            Some(attempt) if attempt.epoch == state.epoch => CellSource {
                cell: cell.clone(),
                target: None,
                args: attempt.args,
                workdir: attempt.workdir,
            },
            Some(_) => return None,
            None => {
                let pending = state.take_pending(cell)?;
                // The first call in a different workspace can be a wait.
                if state.switch_workspace(workspace()) {
                    return None;
                }
                pending
            }
        };
        let hint = failed.then(|| {
            let id = format!("rec{}", NEXT_RECOVERY_ID.fetch_add(1, Ordering::Relaxed));
            let hint = format!(
                "\nRecover: // @exec: {{\"recover\":\"{id}\"}} then @@ <line> with -old/+new lines."
            );
            source.target = Some(id);
            hint
        });
        state.remember(source);
        hint
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
