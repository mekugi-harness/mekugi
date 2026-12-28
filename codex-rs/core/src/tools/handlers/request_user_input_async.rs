use super::multi_agents_common::agent_tool_output;
use super::request_user_input_spec::REQUEST_USER_INPUT_ASYNC_TOOL_NAME as TOOL_NAME;
use crate::function_tool::FunctionCallError;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::handlers::parse_arguments;
use crate::tools::handlers::request_user_input_spec::RequestUserInputToolArgs;
use crate::tools::handlers::request_user_input_spec::normalize_request_user_input_tool_args_detailed;
use crate::tools::handlers::request_user_input_spec::question_parameters;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_protocol::feature_use::FeatureUseEvent;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::AgentMessageDelivery;
use codex_protocol::items::AgentMessageItem;
use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::items::TurnItem;
use codex_protocol::models::MessagePhase;
use codex_protocol::request_user_input::QuestionOptionPreview;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolName;
use codex_tools::ToolSpec;

pub struct RequestUserInputAsyncHandler {
    pub description: String,
}

impl ToolExecutor<ToolInvocation> for RequestUserInputAsyncHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(TOOL_NAME)
    }
    fn spec(&self) -> ToolSpec {
        ToolSpec::Function(ResponsesApiTool {
            name: TOOL_NAME.into(),
            description: self.description.clone(),
            strict: false,
            defer_loading: None,
            parameters: question_parameters(),
            output_schema: Some(
                serde_json::json!({
                    "type":"object","properties":{"ids":{"type":"array","items":{"type":"string"}}},
                    "required":["ids"],"additionalProperties":false
                })
                .into(),
            ),
        })
    }
    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(self.handle_call(invocation))
    }
}

impl RequestUserInputAsyncHandler {
    #[tracing::instrument(skip_all)]
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            session,
            turn,
            call_id,
            payload,
            ..
        } = invocation;
        let ToolPayload::Function { arguments } = payload else {
            return Err(FunctionCallError::RespondToModel(format!(
                "{TOOL_NAME} handler received unsupported payload"
            )));
        };
        let args: RequestUserInputToolArgs = parse_arguments(&arguments)?;
        let args = match normalize_request_user_input_tool_args_detailed(args) {
            Ok(args) => args,
            Err(err) => {
                if err.is_preview_figure() {
                    session.services.local_agent_runtime.record_feature_use(
                        session.thread_id,
                        call_id.clone(),
                        FeatureUseEvent::AsyncPreviewFigureRejected,
                    );
                }
                return Err(FunctionCallError::RespondToModel(err.into_message()));
            }
        };
        let mut with_options = 0;
        let mut recommendations = 0;
        let mut preview_text_options = 0u64;
        let mut preview_figure_options = 0u64;
        for question in &args.questions {
            if let Some(options) = &question.options {
                with_options += 1;
                for option in options {
                    recommendations += u64::from(option.recommended);
                    match option.preview {
                        Some(QuestionOptionPreview::Text { .. }) => {
                            preview_text_options = preview_text_options.saturating_add(1);
                        }
                        Some(QuestionOptionPreview::Figure { .. }) => {
                            preview_figure_options = preview_figure_options.saturating_add(1);
                        }
                        None => {}
                    }
                }
            }
        }
        session.services.local_agent_runtime.record_feature_use(
            session.thread_id,
            call_id.clone(),
            FeatureUseEvent::AsyncQuestionsObserved {
                questions: args.questions.len() as u64,
                preview_text_options,
                preview_figure_options,
            },
        );
        session
            .feature_history
            .count(&turn.sub_id, "questionsWithOptions", with_options);
        session
            .feature_history
            .count(&turn.sub_id, "recommendations", recommendations);
        let ids = session.allocate_question_ids(args.questions.len()).await;
        let questions = args
            .questions
            .into_iter()
            .zip(&ids)
            .map(|(question, id)| AsyncUserInputQuestion {
                id: id.clone(),
                header: question.header,
                question: question.question,
                options: question.options,
            })
            .collect::<Vec<_>>();
        let text = questions
            .iter()
            .map(|question| {
                let mut lines = vec![question.question.clone()];
                if let Some(options) = &question.options {
                    lines.extend(options.iter().map(|option| format!("- {}", option.label)));
                }
                lines.join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        session.remember_async_questions(&questions).await;
        let item = TurnItem::AgentMessage(AgentMessageItem {
            moderation: None,
            id: call_id,
            content: vec![AgentMessageContent::Text { text }],
            phase: Some(MessagePhase::FinalAnswer),
            memory_citation: None,
            delivery: Some(AgentMessageDelivery::Async),
            questions: Some(questions),
        });
        let mut away = session.services.local_agent_runtime.away_mode.subscribe();
        let mut elicitation = away
            .borrow()
            .enabled
            .then(|| session.services.elicitations.register());
        session.emit_turn_item_started(turn.as_ref(), &item).await;
        session.emit_turn_item_completed(turn.as_ref(), item).await;
        // Async answers already arrive as user messages. Hold this tool result
        // until a user action clears Away, without inventing a second question.
        let state = *away.borrow_and_update();
        if state.enabled {
            elicitation.get_or_insert_with(|| session.services.elicitations.register());
            let _ = away
                .wait_for(|current| current.revision != state.revision)
                .await;
        }
        Ok(agent_tool_output(TOOL_NAME, serde_json::json!({"ids":ids})))
    }
}

impl CoreToolRuntime for RequestUserInputAsyncHandler {
    // Away mode holds the result until the user returns.
    fn pauses_cell_deadline(&self) -> bool {
        true
    }
}
