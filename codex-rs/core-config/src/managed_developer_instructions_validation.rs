use codex_config::Sourced;
use codex_context_fragments::ContextualUserFragment;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ContentItemMetadata;
use codex_protocol::models::input_text;
use codex_utils_string::approx_bytes_for_tokens;
use codex_utils_string::approx_tokens_from_byte_count;
use std::io;

pub const MAX_MANAGED_DEVELOPER_INSTRUCTIONS_TOKENS: usize = 10_000;
pub const REPLACEMENT_NOTICE: &str = "These managed developer instructions replace all previously provided managed developer instructions.";
pub const REMOVAL_NOTICE: &str =
    "The previously provided managed developer instructions no longer apply.";

/// A requirements-owned developer message, kept separate from client instructions.
#[derive(Clone, Debug)]
pub struct ManagedDeveloperInstructions {
    pub instructions: String,
}

impl ContextualUserFragment for ManagedDeveloperInstructions {
    fn content_metadata(&self) -> ContentItemMetadata {
        ContentItemMetadata::developer_instructions(/*from_additional_requirements*/ true)
    }

    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("managed_config.developer_instructions".to_string())
    }

    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        (
            "<managed_developer_instructions>",
            "</managed_developer_instructions>",
        )
    }

    fn body(&self) -> ContentItem {
        input_text(format!("\n{}\n", self.instructions))
    }
}

/// Reject oversized policy rather than silently dropping part of its instructions.
pub fn validate_managed_developer_instructions(
    requirement: Option<&Sourced<String>>,
) -> io::Result<()> {
    let Some(requirement) = requirement else {
        return Ok(());
    };
    // Reserve the notice used when an existing conversation receives a new policy.
    let overhead = ManagedDeveloperInstructions {
        instructions: format!("{REPLACEMENT_NOTICE}\n\n"),
    }
    .render()
    .into_text()
    .unwrap_or_default()
    .len();
    let rendered_bytes = requirement.value.len().saturating_add(overhead);
    if rendered_bytes > approx_bytes_for_tokens(MAX_MANAGED_DEVELOPER_INSTRUCTIONS_TOKENS) {
        let estimated_tokens = approx_tokens_from_byte_count(rendered_bytes);
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "`additional_developer_instructions` from {} exceeds the model-context limit of {MAX_MANAGED_DEVELOPER_INSTRUCTIONS_TOKENS} estimated tokens ({estimated_tokens} including context markers)",
                requirement.source,
            ),
        ));
    }
    Ok(())
}
