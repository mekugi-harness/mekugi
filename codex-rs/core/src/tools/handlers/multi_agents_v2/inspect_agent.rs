use super::analytics::ToolCallAnalytics;
use super::*;
use crate::tools::handlers::multi_agents_spec::create_inspect_agent_tool;
use codex_app_server_protocol::Thread;
use codex_tools::ToolSpec;

pub(crate) struct Handler;

impl ToolExecutor<ToolInvocation> for Handler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("inspect_agent")
    }
    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }
    fn spec(&self) -> ToolSpec {
        create_inspect_agent_tool()
    }
    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let args: InspectAgentArgs =
                parse_arguments(&function_arguments(invocation.payload.clone())?)?;
            let mut analytics = ToolCallAnalytics::new(&invocation, CollabAgentTool::InspectAgent);
            let thread =
                if let Some(recipient) = super::foreign::target(&invocation, &args.target).await? {
                    analytics.set_receiver(recipient.id());
                    recipient
                        .inspect()
                        .await
                        .map_err(|e| collab_v2_agent_error(recipient.id(), e))
                } else {
                    let target =
                        resolve_agent_target(&invocation.session, &invocation.turn, &args.target)
                            .await?;
                    analytics.set_receiver(target);
                    invocation
                        .session
                        .services
                        .local_agent_runtime
                        .read_thread_details(target)
                        .await
                        .map_err(|error| collab_v2_agent_error(target, error))
                };
            if let Ok(thread) = &thread {
                let name = codex_protocol::ThreadId::from_string(&thread.id)
                    .ok()
                    .and_then(|id| {
                        invocation
                            .session
                            .services
                            .local_agent_runtime
                            .ensure_agent_known(id)
                            .ok()
                            .and_then(|metadata| metadata.agent_path)
                    })
                    .map_or_else(|| args.target.clone(), String::from);
                emit_collab_observation(
                    &invocation.session,
                    &invocation.turn,
                    analytics.observation(vec![name], None, CollabAgentToolCallStatus::Completed),
                )
                .await;
            }
            analytics.finish(&thread);
            thread.map(|thread| agent_tool_output("inspect_agent", InspectAgentResult { thread }))
        })
    }
}

impl CoreToolRuntime for Handler {
    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectAgentArgs {
    target: String,
}

#[derive(Debug, Serialize)]
struct InspectAgentResult {
    thread: Thread,
}
