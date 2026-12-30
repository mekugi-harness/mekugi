use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use futures::future::join_all;

use codex_protocol::ThreadId;
use codex_protocol::protocol::HookCompletedEvent;
use codex_protocol::protocol::HookEventName;
use codex_protocol::protocol::HookOutputEntry;
use codex_protocol::protocol::HookOutputEntryKind;
use codex_protocol::protocol::HookRunStatus;
use codex_protocol::protocol::HookRunSummary;
use codex_utils_absolute_path::AbsolutePathBuf;

use super::common;
use crate::engine::ClaudeHooksEngine;
use crate::engine::ConfiguredHandler;
use crate::engine::HandlerRunResult;
use crate::engine::dispatcher;
use crate::engine::output_parser;
use crate::output_spill::AdditionalContext;
use crate::schema::NullableString;
use crate::schema::SessionStartCommandInput;
use crate::schema::SubagentStartCommandInput;

#[derive(Debug, Clone, Copy)]
pub enum SessionStartSource {
    Startup,
    Resume,
    Clear,
    Compact,
    Fork,
}

impl SessionStartSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Resume => "resume",
            Self::Clear => "clear",
            Self::Compact => "compact",
            Self::Fork => "fork",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionStartRequest {
    pub session_id: ThreadId,
    pub cwd: AbsolutePathBuf,
    pub transcript_path: Option<PathBuf>,
    pub model: String,
    pub permission_mode: String,
    pub target: StartHookTarget,
}

#[derive(Debug, Clone)]
pub enum StartHookTarget {
    SessionStart {
        source: SessionStartSource,
    },
    CwdChanged {
        previous_cwd: AbsolutePathBuf,
        turn_id: String,
    },
    SubagentStart {
        turn_id: String,
        agent_id: String,
        agent_type: String,
    },
}

impl StartHookTarget {
    fn event_name(&self) -> HookEventName {
        match self {
            Self::SessionStart { .. } => HookEventName::SessionStart,
            Self::CwdChanged { .. } => HookEventName::CwdChanged,
            Self::SubagentStart { .. } => HookEventName::SubagentStart,
        }
    }

    fn matcher_input(&self) -> Option<&str> {
        match self {
            Self::SessionStart { source } => Some(source.as_str()),
            Self::CwdChanged { .. } => None,
            Self::SubagentStart { agent_type, .. } => Some(agent_type.as_str()),
        }
    }
}

#[derive(Debug)]
pub struct SessionStartOutcome {
    pub hook_events: Vec<HookCompletedEvent>,
    pub should_stop: bool,
    pub stop_reason: Option<String>,
    pub additional_contexts: Vec<crate::HookContext>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionStartHandlerData {
    should_stop: bool,
    stop_reason: Option<String>,
    additional_contexts_for_model: Vec<AdditionalContext>,
}

type StartResults = Vec<dispatcher::ParsedHandler<SessionStartHandlerData>>;

/// Belongs to one queued startup event, not to a source kind or a particular turn.
/// A dispatched asynchronous handler has an empty result; an interrupted synchronous
/// handler has no entry. Keep the original result for the final ordered decision.
#[derive(Default)]
pub struct SessionStartProgress {
    finished: Mutex<Vec<(ConfiguredHandler, StartResults)>>,
}

impl SessionStartProgress {
    fn lock_finished(&self) -> MutexGuard<'_, Vec<(ConfiguredHandler, StartResults)>> {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn result(&self, handler: &ConfiguredHandler) -> Option<StartResults> {
        self.lock_finished()
            .iter()
            .find(|(completed, _)| completed == handler)
            .map(|(_, results)| results.clone())
    }

    fn record(&self, handler: ConfiguredHandler, results: StartResults) {
        self.lock_finished().push((handler, results));
    }
}

pub(crate) fn preview(
    handlers: &[ConfiguredHandler],
    origin: Option<&std::path::Path>,
    request: &SessionStartRequest,
    progress: Option<&SessionStartProgress>,
) -> Vec<HookRunSummary> {
    dispatcher::select_handlers(
        handlers,
        request.target.event_name(),
        request.target.matcher_input(),
    )
    .into_iter()
    .filter(|handler| dispatcher::eligible_in_cwd(handler, origin, request.cwd.as_path()))
    .filter(|handler| !progress.is_some_and(|state| state.result(handler).is_some()))
    .map(|handler| dispatcher::running_summary(&handler))
    .collect()
}

pub(crate) async fn run(
    engine: &ClaudeHooksEngine,
    request: SessionStartRequest,
    turn_id: Option<String>,
    progress: Option<&SessionStartProgress>,
) -> SessionStartOutcome {
    let matched = dispatcher::select_handlers(
        &engine.handlers,
        request.target.event_name(),
        request.target.matcher_input(),
    );
    if matched.is_empty() {
        return SessionStartOutcome {
            hook_events: Vec::new(),
            should_stop: false,
            stop_reason: None,
            additional_contexts: Vec::new(),
        };
    }

    let (input, turn_id) = match request.target {
        StartHookTarget::SessionStart { source } => {
            let input = match serde_json::to_value(SessionStartCommandInput::new(
                request.session_id.to_string(),
                request.transcript_path.clone(),
                request.cwd.display().to_string(),
                request.model.clone(),
                request.permission_mode.clone(),
                source.as_str().to_string(),
            )) {
                Ok(input) => input,
                Err(error) => {
                    return serialization_failure_outcome(
                        common::serialization_failure_hook_events(
                            matched,
                            turn_id,
                            format!("failed to serialize session start hook input: {error}"),
                        ),
                    );
                }
            };
            (input, turn_id)
        }
        StartHookTarget::CwdChanged {
            previous_cwd,
            turn_id,
        } => {
            let input = crate::schema::CwdChangedCommandInput {
                session_id: request.session_id.to_string(),
                turn_id: turn_id.clone(),
                transcript_path: NullableString::from_path(request.transcript_path.clone()),
                previous_cwd: previous_cwd.display().to_string(),
                cwd: request.cwd.display().to_string(),
                hook_event_name: "CwdChanged".to_string(),
                model: request.model.clone(),
                permission_mode: request.permission_mode.clone(),
            };
            (serde_json::json!(input), Some(turn_id))
        }
        StartHookTarget::SubagentStart {
            turn_id: subagent_turn_id,
            agent_id,
            agent_type,
        } => {
            let input = SubagentStartCommandInput {
                session_id: request.session_id.to_string(),
                turn_id: subagent_turn_id.clone(),
                transcript_path: NullableString::from_path(request.transcript_path.clone()),
                cwd: request.cwd.display().to_string(),
                hook_event_name: "SubagentStart".to_string(),
                model: request.model.clone(),
                permission_mode: request.permission_mode.clone(),
                agent_id,
                agent_type,
            };
            let input = match serde_json::to_value(input) {
                Ok(input) => input,
                Err(error) => {
                    return serialization_failure_outcome(
                        common::serialization_failure_hook_events(
                            matched,
                            Some(subagent_turn_id),
                            format!("failed to serialize subagent start hook input: {error}"),
                        ),
                    );
                }
            };
            (input, Some(subagent_turn_id))
        }
    };

    let mut results = if let Some(progress) = progress {
        // Keep the dispatcher responsible for running and scheduling handlers.
        // join_all polls concurrently but returns configuration order. Save each
        // receipt before yielding so cancellation only retries unfinished work.
        let cwd = request.cwd.as_path();
        let input = &input;
        join_all(matched.iter().map(|handler| {
            let turn_id = turn_id.clone();
            async move {
                if let Some(results) = progress.result(handler) {
                    return results;
                }
                let results = dispatcher::execute_handlers(
                    engine,
                    vec![handler.clone()],
                    input,
                    cwd,
                    turn_id,
                    parse_completed,
                )
                .await;
                progress.record(handler.clone(), results.clone());
                results
            }
        }))
        .await
        .into_iter()
        .flatten()
        .collect()
    } else {
        dispatcher::execute_handlers(
            engine,
            matched,
            &input,
            request.cwd.as_path(),
            turn_id,
            parse_completed,
        )
        .await
    };

    let should_stop = results.iter().any(|result| result.data.should_stop);
    let stop_reason = results
        .iter()
        .find_map(|result| result.data.stop_reason.clone());
    let additional_contexts = common::spill_additional_contexts(
        engine.command_runtime.output_spiller(),
        &mut results,
        |data| std::mem::take(&mut data.additional_contexts_for_model),
    )
    .await;

    SessionStartOutcome {
        hook_events: results.into_iter().map(|result| result.completed).collect(),
        should_stop,
        stop_reason,
        additional_contexts,
    }
}

/// Interprets startup and cwd-change context hooks.
///
/// These events have different input payloads but share most output
/// handling: hook JSON can emit warnings/context, invalid JSON-looking stdout
/// fails, and plain stdout becomes model context. Only `SessionStart` honors
/// `continue:false`; `SubagentStart` stays context-injection-only.
fn parse_completed(
    handler: &ConfiguredHandler,
    run_result: HandlerRunResult,
    turn_id: Option<String>,
) -> dispatcher::ParsedHandler<SessionStartHandlerData> {
    let mut entries = Vec::new();
    let mut status = HookRunStatus::Completed;
    let mut should_stop = false;
    let mut stop_reason = None;
    let mut additional_contexts_for_model = Vec::new();

    match run_result.error.as_deref() {
        Some(error) => {
            status = HookRunStatus::Failed;
            entries.push(HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: error.to_string(),
            });
        }
        None => match run_result.exit_code {
            Some(0) => {
                let trimmed_stdout = run_result.stdout.trim();
                if trimmed_stdout.is_empty() {
                } else if let Some(parsed) =
                    output_parser::parse_session_start(&run_result.stdout, handler.event_name)
                {
                    if let Some(system_message) = parsed.universal.system_message {
                        entries.push(HookOutputEntry {
                            kind: HookOutputEntryKind::Warning,
                            text: system_message,
                        });
                    }
                    if let Some(additional_context) = parsed.additional_context {
                        common::append_additional_context(
                            &mut entries,
                            &mut additional_contexts_for_model,
                            handler,
                            additional_context,
                            &run_result.context_metadata,
                        );
                    }
                    let _ = parsed.universal.suppress_output;
                    if handler.can_apply_control_effects()
                        && handler.event_name == HookEventName::SessionStart
                        && !parsed.universal.continue_processing
                    {
                        status = HookRunStatus::Stopped;
                        should_stop = true;
                        stop_reason = parsed.universal.stop_reason.clone();
                        if let Some(stop_reason_text) = parsed.universal.stop_reason {
                            entries.push(HookOutputEntry {
                                kind: HookOutputEntryKind::Stop,
                                text: stop_reason_text,
                            });
                        }
                    }
                } else if output_parser::looks_like_json(&run_result.stdout) {
                    status = HookRunStatus::Failed;
                    entries.push(HookOutputEntry {
                        kind: HookOutputEntryKind::Error,
                        text: match handler.event_name {
                            HookEventName::CwdChanged => {
                                "hook returned invalid cwd change JSON output"
                            }
                            HookEventName::SessionStart => {
                                "hook returned invalid session start JSON output"
                            }
                            HookEventName::SubagentStart => {
                                "hook returned invalid subagent start JSON output"
                            }
                            event_name => {
                                panic!("expected start hook event, got {event_name:?}")
                            }
                        }
                        .to_string(),
                    });
                } else {
                    let additional_context = trimmed_stdout.to_string();
                    common::append_additional_context(
                        &mut entries,
                        &mut additional_contexts_for_model,
                        handler,
                        additional_context,
                        &run_result.context_metadata,
                    );
                }
            }
            Some(exit_code) => {
                status = HookRunStatus::Failed;
                entries.push(HookOutputEntry {
                    kind: HookOutputEntryKind::Error,
                    text: format!("hook exited with code {exit_code}"),
                });
            }
            None => {
                status = HookRunStatus::Failed;
                entries.push(HookOutputEntry {
                    kind: HookOutputEntryKind::Error,
                    text: "hook exited without a status code".to_string(),
                });
            }
        },
    }

    if let Some(reason) = common::apply_failure_policy(handler, &mut status, &mut entries) {
        should_stop = true;
        stop_reason = Some(reason);
    }

    let completed = HookCompletedEvent {
        turn_id,
        run: dispatcher::completed_summary(handler, &run_result, status, entries),
    };

    dispatcher::ParsedHandler {
        completed,
        data: SessionStartHandlerData {
            should_stop,
            stop_reason,
            additional_contexts_for_model,
        },
        completion_order: 0,
    }
}

fn serialization_failure_outcome(hook_events: Vec<HookCompletedEvent>) -> SessionStartOutcome {
    let stop_reason = common::failure_block_reason(&hook_events);
    SessionStartOutcome {
        hook_events,
        should_stop: stop_reason.is_some(),
        stop_reason,
        additional_contexts: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use codex_protocol::protocol::HookEventName;
    use codex_protocol::protocol::HookOutputEntry;
    use codex_protocol::protocol::HookOutputEntryKind;
    use codex_protocol::protocol::HookRunStatus;
    use codex_utils_absolute_path::test_support::PathBufExt;
    use codex_utils_absolute_path::test_support::test_path_buf;
    use pretty_assertions::assert_eq;

    use super::SessionStartHandlerData;
    use super::parse_completed;
    use crate::engine::ConfiguredHandler;
    use crate::engine::HandlerRunResult;
    use crate::output_spill::AdditionalContext;
    use crate::output_spill::AdditionalContextLimit;

    #[test]
    fn cwd_changed_does_not_retarget_project_commands() {
        let global = handler_for(HookEventName::CwdChanged);
        let mut local = global.clone();
        local.source = codex_protocol::protocol::HookSource::Project;
        local.source_path = test_path_buf("/repo/.codex/hooks.json").abs().into();
        let handlers = [global.clone(), local];
        let mut request = super::SessionStartRequest {
            session_id: codex_protocol::ThreadId::new(),
            cwd: test_path_buf("/other").abs(),
            transcript_path: None,
            model: "test".into(),
            permission_mode: "default".into(),
            target: super::StartHookTarget::CwdChanged {
                previous_cwd: test_path_buf("/repo").abs(),
                turn_id: "turn".into(),
            },
        };
        let other = request.cwd.clone();
        let global_only = [super::dispatcher::running_summary(&global)];
        assert_eq!(super::preview(&handlers, None, &request, None), global_only);
        request.cwd = test_path_buf("/repo").abs();
        assert_eq!(
            super::preview(&handlers, Some(other.as_path()), &request, None),
            global_only
        );
        assert_eq!(
            super::preview(&handlers, Some(request.cwd.as_path()), &request, None).len(),
            2
        );
    }

    #[test]
    fn plain_stdout_becomes_model_context() {
        let mut handler = handler();
        handler.additional_context_limit = AdditionalContextLimit::from_config(Some(7));
        let parsed = parse_completed(
            &handler,
            run_result(Some(0), "hello from hook\n", ""),
            /*turn_id*/ None,
        );

        assert_eq!(
            parsed.data,
            SessionStartHandlerData {
                should_stop: false,
                stop_reason: None,
                additional_contexts_for_model: vec![AdditionalContext {
                    context: crate::HookContext::harness(
                        "hello from hook".to_string(),
                        "echo",
                        HookEventName::SessionStart
                    ),
                    limit: AdditionalContextLimit::from_config(Some(7)),
                }],
            }
        );
        assert_eq!(parsed.completed.run.status, HookRunStatus::Completed);
        assert_eq!(
            parsed.completed.run.entries,
            vec![HookOutputEntry {
                kind: HookOutputEntryKind::Context,
                text: "hello from hook".to_string(),
            }]
        );
    }

    #[test]
    fn continue_false_preserves_context_for_later_turns() {
        let parsed = parse_completed(
            &handler(),
            run_result(
                Some(0),
                r#"{"continue":false,"stopReason":"pause","hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"do not inject"}}"#,
                "",
            ),
            /*turn_id*/ None,
        );

        assert_eq!(
            parsed.data,
            SessionStartHandlerData {
                should_stop: true,
                stop_reason: Some("pause".to_string()),
                additional_contexts_for_model: vec![AdditionalContext {
                    context: crate::HookContext::harness(
                        "do not inject".to_string(),
                        "echo",
                        HookEventName::SessionStart
                    ),
                    limit: Default::default(),
                }],
            }
        );
        assert_eq!(parsed.completed.run.status, HookRunStatus::Stopped);
        assert_eq!(
            parsed.completed.run.entries,
            vec![
                HookOutputEntry {
                    kind: HookOutputEntryKind::Context,
                    text: "do not inject".to_string(),
                },
                HookOutputEntry {
                    kind: HookOutputEntryKind::Stop,
                    text: "pause".to_string(),
                },
            ]
        );
    }

    #[test]
    fn invalid_json_like_stdout_fails_instead_of_becoming_model_context() {
        let parsed = parse_completed(
            &handler(),
            run_result(
                Some(0),
                r#"{"hookSpecificOutput":{"hookEventName":"SessionStart""#,
                "",
            ),
            /*turn_id*/ None,
        );

        assert_eq!(
            parsed.data,
            SessionStartHandlerData {
                should_stop: false,
                stop_reason: None,
                additional_contexts_for_model: Vec::new(),
            }
        );
        assert_eq!(parsed.completed.run.status, HookRunStatus::Failed);
        assert_eq!(
            parsed.completed.run.entries,
            vec![HookOutputEntry {
                kind: HookOutputEntryKind::Error,
                text: "hook returned invalid session start JSON output".to_string(),
            }]
        );
    }

    #[test]
    fn subagent_start_plain_stdout_becomes_model_context() {
        let mut handler = handler_for(HookEventName::SubagentStart);
        handler.additional_context_limit = AdditionalContextLimit::from_config(Some(4_096));
        let parsed = parse_completed(
            &handler,
            run_result(Some(0), "hello from subagent hook\n", ""),
            /*turn_id*/ Some("turn-1".to_string()),
        );

        assert_eq!(
            parsed.data,
            SessionStartHandlerData {
                should_stop: false,
                stop_reason: None,
                additional_contexts_for_model: vec![AdditionalContext {
                    context: crate::HookContext::harness(
                        "hello from subagent hook".to_string(),
                        "echo",
                        HookEventName::SubagentStart
                    ),
                    limit: AdditionalContextLimit::from_config(Some(4_096)),
                }],
            }
        );
        assert_eq!(parsed.completed.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(parsed.completed.run.status, HookRunStatus::Completed);
        assert_eq!(
            parsed.completed.run.entries,
            vec![HookOutputEntry {
                kind: HookOutputEntryKind::Context,
                text: "hello from subagent hook".to_string(),
            }]
        );
    }

    #[test]
    fn subagent_start_continue_false_is_ignored() {
        let parsed = parse_completed(
            &handler_for(HookEventName::SubagentStart),
            run_result(
                Some(0),
                r#"{"continue":false,"stopReason":"skip child","hookSpecificOutput":{"hookEventName":"SubagentStart","additionalContext":"child context"}}"#,
                "",
            ),
            /*turn_id*/ Some("turn-1".to_string()),
        );

        assert_eq!(
            parsed.data,
            SessionStartHandlerData {
                should_stop: false,
                stop_reason: None,
                additional_contexts_for_model: vec![AdditionalContext {
                    context: crate::HookContext::harness(
                        "child context".to_string(),
                        "echo",
                        HookEventName::SubagentStart
                    ),
                    limit: Default::default(),
                }],
            }
        );
        assert_eq!(parsed.completed.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(parsed.completed.run.status, HookRunStatus::Completed);
        assert_eq!(
            parsed.completed.run.entries,
            vec![HookOutputEntry {
                kind: HookOutputEntryKind::Context,
                text: "child context".to_string(),
            }]
        );
    }

    fn handler() -> ConfiguredHandler {
        handler_for(HookEventName::SessionStart)
    }

    fn handler_for(event_name: HookEventName) -> ConfiguredHandler {
        ConfiguredHandler {
            builtin: false,
            plugin_trust: None,
            event_name,
            matcher: None,
            timeout_sec: 600,
            status_message: None,
            on_failure: Default::default(),
            include_workspace_roots: false,
            additional_context_limit: Default::default(),
            source_path: test_path_buf("/tmp/hooks.json").abs().into(),
            source: codex_protocol::protocol::HookSource::User,
            display_order: 0,
            kind: crate::engine::ConfiguredHandlerKind::Command {
                command: "echo hook".to_string(),
                r#async: false,
                env: std::collections::HashMap::new(),
            },
        }
    }

    fn run_result(exit_code: Option<i32>, stdout: &str, stderr: &str) -> HandlerRunResult {
        HandlerRunResult {
            structured_content: None,
            context_metadata: codex_protocol::models::ContentItemMetadata::harness(),
            started_at: 1,
            completed_at: 2,
            duration_ms: 1,
            exit_code,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            error: None,
        }
    }
}
