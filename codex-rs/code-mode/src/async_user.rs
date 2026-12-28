//! Async user tool arguments shared by native handlers and MCP delegates.

use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::request_user_input::QuestionOptionPreview;
use codex_protocol::request_user_input::RequestUserInputQuestionOption;
use serde::Deserialize;
use serde_json::Value;

pub const REQUEST_USER_INPUT_ASYNC_TOOL_NAME: &str = "request_user_input_async";
pub const SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME: &str = "send_message_to_user_async";

const MAX_PREVIEW_FIGURE_BYTES: usize = 16 * 1024;
const MAX_TOTAL_PREVIEW_FIGURE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RequestUserInputToolArgs {
    pub questions: Vec<QuestionInput>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuestionInput {
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<QuestionOptionInput>>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuestionOptionInput {
    pub label: String,
    pub description: Option<String>,
    pub preview: Option<String>,
    pub preview_figure: Option<Value>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedRequestUserInputToolArgs {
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

fn normalize_preview_figure(raw_value: Value) -> Result<String, String> {
    let Some(obj) = raw_value.as_object() else {
        return Err("preview_figure must be a JSON object. Use text(figure.help()).".into());
    };
    if obj.get("type").and_then(Value::as_str) == Some("report") {
        return Err(
            "preview_figure does not support report; use a leaf figure type. Use text(figure.help())."
                .into(),
        );
    }
    let raw = raw_value.to_string();
    if raw.len() > MAX_PREVIEW_FIGURE_BYTES {
        return Err(format!(
            "preview_figure exceeds {MAX_PREVIEW_FIGURE_BYTES} bytes"
        ));
    }
    let frozen = crate::validate_figure_json(&raw)?;
    if frozen.len() > MAX_PREVIEW_FIGURE_BYTES {
        return Err(format!(
            "preview_figure exceeds {MAX_PREVIEW_FIGURE_BYTES} bytes"
        ));
    }
    Ok(frozen)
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
    if args.questions.is_empty() {
        return Err(NormalizeRequestUserInputError::Invalid(
            "questions must not be empty".into(),
        ));
    }
    let mut total_figure_bytes = 0usize;
    let mut normalized_questions = Vec::with_capacity(args.questions.len());
    for question in args.questions {
        if question.question.trim().is_empty() {
            return Err(NormalizeRequestUserInputError::Invalid(
                "questions must contain non-empty question text".into(),
            ));
        }
        let normalized_options = match question.options {
            None => None,
            Some(options) => {
                if options.is_empty() || options.iter().any(|option| option.label.trim().is_empty())
                {
                    return Err(NormalizeRequestUserInputError::Invalid(
                        "options must contain at least one non-empty label".into(),
                    ));
                }
                if options.iter().filter(|option| option.recommended).count() > 1 {
                    return Err(NormalizeRequestUserInputError::Invalid(
                        "at most one option may be recommended per question".into(),
                    ));
                }
                let mut out = Vec::with_capacity(options.len());
                for option in options {
                    let preview = match (option.preview, option.preview_figure) {
                        (Some(_), Some(_)) => {
                            return Err(NormalizeRequestUserInputError::PreviewFigure(
                                "option preview and preview_figure are mutually exclusive".into(),
                            ));
                        }
                        (Some(text), None) => Some(QuestionOptionPreview::Text { text }),
                        (None, Some(figure_value)) => {
                            let frozen = normalize_preview_figure(figure_value)
                                .map_err(NormalizeRequestUserInputError::PreviewFigure)?;
                            total_figure_bytes = total_figure_bytes.saturating_add(frozen.len());
                            if total_figure_bytes > MAX_TOTAL_PREVIEW_FIGURE_BYTES {
                                return Err(NormalizeRequestUserInputError::PreviewFigure(
                                    format!(
                                        "total preview_figure payloads exceed {MAX_TOTAL_PREVIEW_FIGURE_BYTES} bytes"
                                    ),
                                ));
                            }
                            Some(QuestionOptionPreview::Figure { figure: frozen })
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
                Some(out)
            }
        };
        normalized_questions.push(NormalizedQuestionInput {
            question: question.question,
            header: question.header,
            options: normalized_options,
        });
    }
    Ok(NormalizedRequestUserInputToolArgs {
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
        let message = self.message.trim();
        if message.is_empty() {
            return Err("message must not be empty".to_string());
        }
        Ok(message.to_string())
    }
}

/// Receipt questions can survive MCP reconnects and replay across sessions.
pub fn async_questions(args: Value) -> Result<Vec<AsyncUserInputQuestion>, String> {
    let parsed: RequestUserInputToolArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid request_user_input_async arguments: {err}"))?;
    let normalized = normalize_request_user_input_tool_args_detailed(parsed)
        .map_err(NormalizeRequestUserInputError::into_message)?;
    Ok(normalized
        .questions
        .into_iter()
        .map(|q| AsyncUserInputQuestion {
            id: format!("q{}", uuid::Uuid::new_v4().as_u128() as u64),
            question: q.question,
            header: q.header,
            options: q.options,
        })
        .collect())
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
