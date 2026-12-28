use super::multi_agents_common::agent_tool_output;
use super::parse_arguments;
use crate::ThreadConfigSnapshot;
use crate::function_tool::FunctionCallError;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use codex_protocol::items::FunctionCallOutputItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

const NAME: &str = "schedule_wakeup";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alarm {
    after: Option<String>,
    at: Option<DateTime<Utc>>,
    reason: Option<String>,
}

impl Alarm {
    fn deadline(&self, now: DateTime<Utc>) -> Result<DateTime<Utc>, &'static str> {
        if self
            .reason
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 512)
        {
            return Err("reason must be 1-512 bytes of nonblank text");
        }
        let due = match (self.after.as_deref(), self.at) {
            (None, Some(at)) => at,
            (Some(delay), None) => {
                let invalid = "use a positive integer followed by s, m, h or d";
                let unit = match delay.as_bytes().last() {
                    Some(b's') => 1,
                    Some(b'm') => 60,
                    Some(b'h') => 3600,
                    Some(b'd') => 86400,
                    _ => return Err(invalid),
                };
                delay[..delay.len() - 1]
                    .parse::<i64>()
                    .ok()
                    .and_then(|n| n.checked_mul(unit))
                    .and_then(TimeDelta::try_seconds)
                    .and_then(|delta| now.checked_add_signed(delta))
                    .ok_or(invalid)?
            }
            _ => return Err("provide exactly one of after or at"),
        };
        if due.timestamp_millis() <= now.timestamp_millis() {
            return Err("wake-up must be in the future");
        }
        Ok(due)
    }
}

impl ThreadConfigSnapshot {
    /// A timer must not silently move work to another executor or permission scope.
    pub fn wakeup_scope(&self) -> String {
        let environments = self
            .environment_selections()
            .iter()
            .map(|env| (&env.environment_id, &env.cwd, &env.workspace_roots))
            .collect::<Vec<_>>();
        json!([
            self.cwd(),
            environments,
            self.permission_profile,
            self.approval_policy,
            self.approvals_reviewer
        ])
        .to_string()
    }
}

impl Session {
    /// Transcript evidence, independent of what the enclosing JS cell prints.
    #[tracing::instrument(skip_all)]
    pub(crate) async fn emit_wakeup_receipt(
        &self,
        turn: &TurnContext,
        id: &str,
        at: DateTime<Utc>,
        reason: Option<&str>,
        name: &str,
    ) {
        self.send_event(
            turn,
            EventMsg::ItemCompleted(ItemCompletedEvent {
                thread_id: self.thread_id,
                turn_id: turn.sub_id.clone(),
                item: TurnItem::FunctionCallOutput(FunctionCallOutputItem {
                    id: format!("wakeup:{name}:{id}"),
                    namespace: Some("functions".into()),
                    name: name.into(),
                    output: FunctionCallOutputBody::Text(
                        json!({"at": at, "reason": reason}).to_string(),
                    ),
                }),
                content_token_count: None,
                started_at_ms: None,
                completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
            }),
        )
        .await;
    }
}

pub(crate) struct ScheduleWakeup;

impl ToolExecutor<ToolInvocation> for ScheduleWakeup {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(NAME)
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        false
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec::Function(ResponsesApiTool {
            name: NAME.to_string(),
            description: r#"For a user-requested future check, schedule one wake-up instead of sleeping or polling. Use after: "5m" or at: an RFC 3339 timestamp with offset. Resumes this thread when idle, even after restart."#.to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(BTreeMap::from([
                ("after".into(), JsonSchema::string(Some("Delay: e.g. 30s, 5m, 24h, 2d.".into()))),
                ("at".into(), JsonSchema::string(Some("RFC 3339 timestamp with offset.".into()))),
                ("reason".into(), JsonSchema::string(Some("Reminder label, 1–512 bytes.".into()))),
            ]), None, Some(false.into())),
            output_schema: Some(json!({
                "type":"object", "properties":{"id":{"type":"string"}, "at":{"type":"string"}},
                "required":["id","at"],"additionalProperties":false
            }).into()),
        })
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let ToolPayload::Function { arguments } = &invocation.payload else {
                return Err(FunctionCallError::RespondToModel(
                    "expected a function call".into(),
                ));
            };
            let alarm: Alarm = parse_arguments(arguments)?;
            let at = alarm
                .deadline(Utc::now())
                .map_err(|e| FunctionCallError::RespondToModel(e.into()))?;
            let db = invocation.session.state_db().ok_or_else(|| {
                FunctionCallError::RespondToModel("requires a persistent thread".into())
            })?;
            let config = invocation.session.thread_config_snapshot().await;
            let id = db
                .schedule_wakeup(
                    invocation.session.thread_id,
                    at.timestamp_millis(),
                    alarm.reason.as_deref(),
                    &config.wakeup_scope(),
                )
                .await
                .map_err(|err| {
                    FunctionCallError::RespondToModel(format!("could not schedule wake-up: {err}"))
                })?;
            invocation
                .session
                .emit_wakeup_receipt(&invocation.turn, &id, at, alarm.reason.as_deref(), NAME)
                .await;
            Ok(agent_tool_output(NAME, json!({"id": id, "at": at})))
        })
    }
}

impl CoreToolRuntime for ScheduleWakeup {}

#[cfg(test)]
#[path = "schedule_wakeup_tests.rs"]
mod tests;
