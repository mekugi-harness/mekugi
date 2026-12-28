use super::parse_arguments;
use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_tools::ToolName;
use codex_tools::ToolSpec;

const NAME: &str = "switch_project";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    cwd: String,
}

pub(crate) struct SwitchProject;

impl ToolExecutor<ToolInvocation> for SwitchProject {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(NAME)
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        false
    }

    fn spec(&self) -> ToolSpec {
        codex_tools::code_mode_mcp_contract::switch_project_tool_spec()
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
            let args: Args = parse_arguments(arguments)?;
            let cwd = invocation
                .session
                .switch_project(&invocation.step_context, invocation.call_id, args.cwd)
                .await
                .map_err(FunctionCallError::RespondToModel)?;
            Ok(boxed_tool_output(FunctionToolOutput::from_text(
                format!("Project: {}", cwd.display()),
                Some(true),
            )))
        })
    }
}

impl CoreToolRuntime for SwitchProject {
    // Don't drop a settings commit between publication and persistence.
    fn finishes_on_cancellation(&self) -> bool {
        true
    }
}
