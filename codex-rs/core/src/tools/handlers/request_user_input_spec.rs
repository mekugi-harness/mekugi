use codex_protocol::request_user_input::QuestionOptionPreview;
use codex_protocol::request_user_input::RequestUserInputQuestionOption;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiNamespace;
use codex_tools::ResponsesApiNamespaceTool;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const MESSAGE_USER_NAMESPACE: &str = "message_user";
pub(crate) const REQUEST_USER_INPUT_ASYNC_TOOL_NAME: &str = "request_user_input_async";
pub(crate) const SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME: &str = "send_message_to_user_async";

const MAX_PREVIEW_FIGURE_BYTES: usize = 16 * 1024;
const MAX_TOTAL_PREVIEW_FIGURE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub(in crate::tools) enum AsyncUserToolNamespace {
    Functions,
    MessageUser,
}

impl AsyncUserToolNamespace {
    pub(in crate::tools) fn tool_name(self, name: &str) -> ToolName {
        match self {
            Self::Functions => ToolName::plain(name),
            Self::MessageUser => ToolName::namespaced(MESSAGE_USER_NAMESPACE, name),
        }
    }

    pub(super) fn spec(self, tool: ResponsesApiTool) -> ToolSpec {
        match self {
            Self::Functions => ToolSpec::Function(tool),
            Self::MessageUser => message_user_spec(tool),
        }
    }
}

fn message_user_spec(tool: ResponsesApiTool) -> ToolSpec {
    ToolSpec::Namespace(ResponsesApiNamespace {
        name: MESSAGE_USER_NAMESPACE.to_string(),
        description: "Ask the user questions.".to_string(),
        tools: vec![ResponsesApiNamespaceTool::Function(tool)],
    })
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequestUserInputToolArgs {
    pub questions: Vec<QuestionInput>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionInput {
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<QuestionOptionInput>>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionOptionInput {
    pub label: String,
    pub description: Option<String>,
    pub preview: Option<String>,
    pub preview_figure: Option<Value>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NormalizedRequestUserInputToolArgs {
    pub questions: Vec<NormalizedQuestionInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NormalizedQuestionInput {
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<RequestUserInputQuestionOption>>,
}

pub(crate) fn question_parameters() -> JsonSchema {
    let mut preview_figure = JsonSchema::object(BTreeMap::new(), None, Some(true.into()));
    preview_figure.description = Some(
        "Leaf Code Mode figure object (no report; call text(figure.help()) first). Exclusive with preview."
            .into(),
    );

    let option = JsonSchema::object(
        BTreeMap::from([
            (
                "label".into(),
                JsonSchema::string(Some("Short user-facing label.".into())),
            ),
            (
                "description".into(),
                JsonSchema::string(Some("Impact or tradeoff of this choice.".into())),
            ),
            (
                "preview".into(),
                JsonSchema::string(Some(
                    "Plain text or Markdown picker preview (no HTML) for appearance or interaction choices, showing the same concrete example under each option. Exclusive with preview_figure."
                        .into(),
                )),
            ),
            ("preview_figure".into(), preview_figure),
            (
                "recommended".into(),
                JsonSchema::boolean(Some(
                    "At most one per question; preserves option order.".into(),
                )),
            ),
        ]),
        Some(vec!["label".into()]),
        Some(false.into()),
    );
    let mut options = JsonSchema::array(
        option,
        Some("Choices in order (UI adds Other); omit for free text.".into()),
    );
    options.min_items = Some(1);
    let question = JsonSchema::object(
        BTreeMap::from([
            (
                "question".into(),
                JsonSchema::string(Some("Complete question shown to the user.".into())),
            ),
            (
                "header".into(),
                JsonSchema::string(Some("Optional short UI heading.".into())),
            ),
            ("options".into(), options),
        ]),
        Some(vec!["question".into()]),
        Some(false.into()),
    );
    let mut questions = JsonSchema::array(
        question,
        Some("One or more questions. Runtime assigns session-unique IDs.".into()),
    );
    questions.min_items = Some(1);
    JsonSchema::object(
        BTreeMap::from([("questions".into(), questions)]),
        Some(vec!["questions".into()]),
        Some(false.into()),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NormalizeRequestUserInputError {
    Invalid(String),
    PreviewFigure(String),
}

impl NormalizeRequestUserInputError {
    pub(crate) fn is_preview_figure(&self) -> bool {
        matches!(self, Self::PreviewFigure(_))
    }

    pub(crate) fn into_message(self) -> String {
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
    let frozen = codex_code_mode::validate_figure_json(&raw)?;
    if frozen.len() > MAX_PREVIEW_FIGURE_BYTES {
        return Err(format!(
            "preview_figure exceeds {MAX_PREVIEW_FIGURE_BYTES} bytes"
        ));
    }
    Ok(frozen)
}

#[cfg(test)]
pub(crate) fn normalize_request_user_input_tool_args(
    args: RequestUserInputToolArgs,
) -> Result<NormalizedRequestUserInputToolArgs, String> {
    normalize_request_user_input_tool_args_detailed(args)
        .map_err(NormalizeRequestUserInputError::into_message)
}

pub(crate) fn normalize_request_user_input_tool_args_detailed(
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

#[cfg(test)]
#[path = "request_user_input_spec_tests.rs"]
mod tests;
