use super::analytics::ToolCallAnalytics;
use super::message_tool::SendMessageArgs;
use super::message_tool::handle_message_string_tool;
use super::message_tool::message_content;
use super::*;
use crate::agent::types::MessageDeliveryMode;
use crate::tools::context::FunctionToolOutput;
use crate::tools::handlers::multi_agents_spec::create_send_message_tool;
use codex_extension_items::AgentSideQuestionItem;
use codex_extension_items::ExtensionItem;
use codex_tools::ToolSpec;

pub(crate) struct Handler;

impl ToolExecutor<ToolInvocation> for Handler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("send_message")
    }

    fn spec(&self) -> ToolSpec {
        create_send_message_tool()
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let mut analytics = ToolCallAnalytics::new(&invocation, CollabAgentTool::SendMessage);
            let result = self.handle_call(invocation, &mut analytics).await;
            analytics.finish(&result);
            result
        })
    }
}

impl Handler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
        analytics: &mut ToolCallAnalytics,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let arguments = function_arguments(invocation.payload.clone())?;
        let args: SendMessageArgs = parse_arguments(&arguments)?;
        // Keep only the authored question, not sources expanded in the recipient context.
        let observed_question = (args.btw && plaintext_message_source(&invocation.source))
            .then(|| args.message.clone());
        if let Some(recipient) = super::foreign::target(&invocation, &args.target).await? {
            use codex_protocol::feature_use::FeatureUseEvent;
            let runtime = &invocation.session.services.local_agent_runtime;
            let message = match message_content(args.message) {
                Ok(message) => message,
                Err(error) => {
                    if args.btw {
                        runtime.record_feature_use(
                            invocation.session.thread_id,
                            invocation.call_id.clone(),
                            FeatureUseEvent::SideQuestionRejected,
                        );
                    }
                    return Err(error);
                }
            };
            let sources = crate::context_sources::has_message_sources(&message);
            let target = recipient.id();
            analytics.set_receiver(target);
            let text = if args.btw {
                if let Err(error) = recipient.ensure_side_thread_supported().await {
                    runtime.record_feature_use(
                        invocation.session.thread_id,
                        invocation.call_id.clone(),
                        FeatureUseEvent::SideQuestionRejected,
                    );
                    return Err(collab_v2_agent_error(target, error));
                }
                runtime.record_feature_use(
                    invocation.session.thread_id,
                    invocation.call_id.clone(),
                    FeatureUseEvent::MessageAccepted { sources, btw: true },
                );
                let answer = recipient.answer(&message).await.map_err(|e| {
                    runtime.record_feature_use(
                        invocation.session.thread_id,
                        invocation.call_id.clone(),
                        FeatureUseEvent::SideQuestionFailed,
                    );
                    collab_v2_agent_error(target, e)
                })?;
                if let Some(question) = observed_question {
                    observe_side_answer(&invocation, target.to_string(), question, &answer).await;
                }
                answer
            } else {
                recipient
                    .message(&message, &invocation.turn.sub_id, &invocation.call_id)
                    .await
                    .map_err(|e| collab_v2_agent_error(target, e))?;
                emit_collab_observation(
                    &invocation.session,
                    &invocation.turn,
                    analytics.observation(
                        vec![target.to_string()],
                        plaintext_message_source(&invocation.source).then_some(message),
                        CollabAgentToolCallStatus::Completed,
                    ),
                )
                .await;
                runtime.record_feature_use(
                    invocation.session.thread_id,
                    invocation.call_id.clone(),
                    FeatureUseEvent::MessageAccepted {
                        sources,
                        btw: false,
                    },
                );
                String::new()
            };
            return Ok(boxed_tool_output(FunctionToolOutput::from_text(
                text,
                Some(true),
            )));
        }
        if args.btw {
            use codex_protocol::feature_use::FeatureUseEvent;
            let runtime = &invocation.session.services.local_agent_runtime;
            let prepared = async {
                let question = message_content(args.message)?;
                let sources = crate::context_sources::has_message_sources(&question);
                let target =
                    resolve_agent_target(&invocation.session, &invocation.turn, &args.target)
                        .await?;
                analytics.set_receiver(target);
                runtime
                    .ensure_side_question_supported(target)
                    .await
                    .map_err(|error| collab_v2_agent_error(target, error))?;
                let question = runtime
                    .acquire_recipient_message(target, &question, &invocation.cancellation_token)
                    .await
                    .map_err(|error| collab_v2_agent_error(target, error))?;
                Ok::<_, FunctionCallError>((target, question, sources))
            }
            .await;
            let (target, question, sources) = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    runtime.record_feature_use(
                        invocation.session.thread_id,
                        invocation.call_id.clone(),
                        FeatureUseEvent::SideQuestionRejected,
                    );
                    return Err(error);
                }
            };
            runtime.record_feature_use(
                invocation.session.thread_id,
                invocation.call_id.clone(),
                FeatureUseEvent::MessageAccepted { sources, btw: true },
            );
            let answer = runtime
                .answer_recipient_side_question(
                    target,
                    question,
                    None,
                    invocation.cancellation_token.clone(),
                )
                .await
                .map_err(|error| {
                    runtime.record_feature_use(
                        invocation.session.thread_id,
                        invocation.call_id.clone(),
                        FeatureUseEvent::SideQuestionFailed,
                    );
                    collab_v2_agent_error(target, error)
                })?;
            if let Some(question) = observed_question {
                let name = runtime
                    .ensure_agent_known(target)
                    .ok()
                    .and_then(|metadata| metadata.agent_path)
                    .map_or_else(|| target.to_string(), String::from);
                observe_side_answer(&invocation, name, question, &answer).await;
            }
            return Ok(boxed_tool_output(FunctionToolOutput::from_text(
                answer,
                Some(true),
            )));
        }
        handle_message_string_tool(
            invocation,
            MessageDeliveryMode::QueueOnly,
            args.target,
            args.message,
            analytics,
        )
        .await
        .map(boxed_tool_output)
    }
}

async fn observe_side_answer(
    invocation: &ToolInvocation,
    target: String,
    question: String,
    answer: &str,
) {
    let item = TurnItem::Extension(ExtensionItem::AgentSideQuestion(AgentSideQuestionItem {
        id: invocation.call_id.clone(),
        target,
        question,
        answer: answer.to_owned(),
    }));
    invocation
        .session
        .emit_turn_item_started(&invocation.turn, &item)
        .await;
    invocation
        .session
        .emit_turn_item_completed(&invocation.turn, item)
        .await;
}

impl CoreToolRuntime for Handler {
    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }
}
