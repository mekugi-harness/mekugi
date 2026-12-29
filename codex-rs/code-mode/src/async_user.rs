//! Async user tool arguments shared by native handlers and MCP delegates.

use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::request_user_input::QuestionOptionPreview;
use codex_protocol::request_user_input::RequestUserInputQuestionOption;
use serde::Deserialize;
use serde_json::Value;

pub const REQUEST_USER_INPUT_ASYNC_TOOL_NAME: &str = "request_user_input_async";
pub const SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME: &str = "send_message_to_user_async";

const MAX_BODY_UI_BLOCKS: usize = 8;
const MAX_PREVIEW_UI_BYTES: usize = 16 * 1024;
const MAX_TOTAL_PREVIEW_UI_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RequestUserInputToolArgs {
    pub questions: Vec<QuestionInput>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuestionInput {
    pub question: String,
    pub body_ui: Option<String>,
    pub header: Option<String>,
    pub options: Option<Vec<QuestionOptionInput>>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuestionOptionInput {
    pub label: String,
    pub description: Option<String>,
    pub preview: Option<String>,
    pub preview_ui: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedRequestUserInputToolArgs {
    /// Frozen Markdown blocks above the batch, separate from answer matching.
    pub body: String,
    pub invocations: std::collections::BTreeMap<String, u64>,
    pub questions: Vec<NormalizedQuestionInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedQuestionInput {
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<RequestUserInputQuestionOption>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NormalizeRequestUserInputError {
    Invalid(String),
    PreviewFigure(String),
}

impl NormalizeRequestUserInputError {
    pub fn is_preview_figure(&self) -> bool {
        matches!(self, Self::PreviewFigure(_))
    }

    pub fn into_message(self) -> String {
        match self {
            Self::Invalid(msg) | Self::PreviewFigure(msg) => msg,
        }
    }
}

fn normalize_options(
    options: Vec<QuestionOptionInput>,
    total_ui_bytes: &mut usize,
    invocations: &mut std::collections::BTreeMap<String, u64>,
) -> Result<Vec<RequestUserInputQuestionOption>, NormalizeRequestUserInputError> {
    use NormalizeRequestUserInputError::{Invalid, PreviewFigure};

    if options.is_empty() || options.iter().any(|option| option.label.trim().is_empty()) {
        return Err(Invalid(
            "options must contain at least one non-empty label".into(),
        ));
    }
    if options.iter().filter(|option| option.recommended).count() > 1 {
        return Err(Invalid(
            "at most one option may be recommended per question".into(),
        ));
    }

    let mut out = Vec::with_capacity(options.len());
    for option in options {
        let preview = match (option.preview, option.preview_ui) {
            (Some(_), Some(_)) => {
                return Err(PreviewFigure(
                    "option preview and preview_ui are mutually exclusive".into(),
                ));
            }
            (Some(text), None) => Some(QuestionOptionPreview::Text { text }),
            (None, Some(source)) => {
                let oversized =
                    || PreviewFigure(format!("preview_ui exceeds {MAX_PREVIEW_UI_BYTES} bytes"));
                if source.len() > MAX_PREVIEW_UI_BYTES {
                    return Err(oversized());
                }
                let figure = crate::compile_ui_counted(&source, invocations)
                    .map_err(|err| PreviewFigure(format!("preview_ui: {err}")))?;
                if figure.len() > MAX_PREVIEW_UI_BYTES {
                    return Err(oversized());
                }
                *total_ui_bytes += figure.len();
                if *total_ui_bytes > MAX_TOTAL_PREVIEW_UI_BYTES {
                    return Err(PreviewFigure(format!(
                        "total preview_ui payloads exceed {MAX_TOTAL_PREVIEW_UI_BYTES} bytes"
                    )));
                }
                Some(QuestionOptionPreview::Figure { figure })
            }
            (None, None) => None,
        };
        out.push(RequestUserInputQuestionOption {
            label: option.label,
            description: option.description,
            preview,
            recommended: option.recommended,
        });
    }
    Ok(out)
}

#[cfg(test)]
fn normalize_request_user_input_tool_args(
    args: RequestUserInputToolArgs,
) -> Result<NormalizedRequestUserInputToolArgs, String> {
    normalize_request_user_input_tool_args_detailed(args)
        .map_err(NormalizeRequestUserInputError::into_message)
}

pub fn normalize_request_user_input_tool_args_detailed(
    args: RequestUserInputToolArgs,
) -> Result<NormalizedRequestUserInputToolArgs, NormalizeRequestUserInputError> {
    use NormalizeRequestUserInputError::Invalid;

    if args.questions.is_empty() {
        return Err(Invalid("questions must not be empty".into()));
    }
    let mut body = String::new();
    let mut invocations = Default::default();
    let mut body_blocks = 0;
    let mut total_ui_bytes = 0usize;
    let mut normalized_questions = Vec::with_capacity(args.questions.len());
    for question in args.questions {
        if question.question.trim().is_empty() {
            return Err(Invalid(
                "questions must contain non-empty question text".into(),
            ));
        }
        // Only body_ui may introduce a view into the question Markdown.
        if let Some(source) = question.body_ui {
            body_blocks += 1;
            if body_blocks > MAX_BODY_UI_BLOCKS {
                return Err(Invalid(format!(
                    "at most {MAX_BODY_UI_BLOCKS} body_ui blocks per call"
                )));
            }
            let view = crate::compile_ui_counted(&source, &mut invocations)
                .map_err(|err| Invalid(format!("body_ui: {err}")))?;
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str("```mekugi-view\n");
            body.push_str(&view);
            body.push_str("\n```");
        }
        let options = question
            .options
            .map(|options| normalize_options(options, &mut total_ui_bytes, &mut invocations))
            .transpose()?;
        normalized_questions.push(NormalizedQuestionInput {
            question: question.question.replace("mekugi-view", "mekugi\\-view"),
            header: question.header,
            options,
        });
    }
    Ok(NormalizedRequestUserInputToolArgs {
        body,
        invocations,
        questions: normalized_questions,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendMessageToUserAsyncArgs {
    message: String,
}

impl SendMessageToUserAsyncArgs {
    pub fn into_message(self) -> Result<String, String> {
        self.into_counted_message().map(|(message, _)| message)
    }

    pub fn into_counted_message(
        self,
    ) -> Result<(String, std::collections::BTreeMap<String, u64>), String> {
        let mut message = self.message.trim().to_owned();
        if message.is_empty() {
            return Err("message must not be empty".to_string());
        }
        let compiled = crate::compile_answer_with_errors(&mut message);
        if !compiled.errors.is_empty() {
            return Err(format!("mekugi-ui error: {}", compiled.errors.join("; ")));
        }
        Ok((message, compiled.invocations))
    }
}

impl NormalizedQuestionInput {
    pub fn with_id(self, id: String) -> AsyncUserInputQuestion {
        AsyncUserInputQuestion {
            id,
            question: self.question,
            header: self.header,
            options: self.options,
        }
    }
}

/// Receipt questions can survive MCP reconnects and replay across sessions.
/// Return the display body separately, so the caller only sends IDs to the model.
pub fn async_questions(args: Value) -> Result<(String, Vec<AsyncUserInputQuestion>), String> {
    let parsed: RequestUserInputToolArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid request_user_input_async arguments: {err}"))?;
    let normalized = normalize_request_user_input_tool_args_detailed(parsed)
        .map_err(NormalizeRequestUserInputError::into_message)?;
    let questions = normalized
        .questions
        .into_iter()
        .map(|q| q.with_id(format!("q{}", uuid::Uuid::new_v4().as_u128() as u64)))
        .collect();
    Ok((normalized.body, questions))
}

/// Validate and trim a message with the native handler's argument type.
pub fn async_message(args: Value) -> Result<String, String> {
    let args: SendMessageToUserAsyncArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid send_message_to_user_async arguments: {err}"))?;
    args.into_message()
}

#[cfg(test)]
#[path = "async_user_tests.rs"]
mod tests;
