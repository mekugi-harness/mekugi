use super::ContextualUserFragment;
use codex_hooks::HookContext;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ContentItemMetadata;
use codex_protocol::models::input_text;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HookAdditionalContext {
    context: HookContext,
}

impl HookAdditionalContext {
    pub(crate) fn new(
        mut context: HookContext,
        wire_api: codex_model_provider_info::WireApi,
    ) -> Self {
        if wire_api == codex_model_provider_info::WireApi::GeminiWeb {
            let mut name = String::new();
            super::environment_context::push_xml_escaped_text(&mut name, &context.name);
            context.text = format!(
                "<hook name=\"{name}\" event=\"{}\">\n{}\n</hook>",
                context.event_name(),
                context.text
            );
        }
        Self { context }
    }
}

impl ContextualUserFragment for HookAdditionalContext {
    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("hooks.additional_context".to_string())
    }

    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("", "")
    }

    fn body(&self) -> ContentItem {
        input_text(self.context.text.clone())
    }

    fn content_metadata(&self) -> ContentItemMetadata {
        self.context.metadata.clone()
    }
}
