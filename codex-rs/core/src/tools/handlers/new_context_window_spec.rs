use codex_protocol::openai_models::ToolMessage;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolSpec;
use codex_tools::with_catalog_tool_message;
use std::collections::BTreeMap;

pub(crate) const NEW_CONTEXT_WINDOW_TOOL_NAME: &str = "new_context";

pub fn create_new_context_window_tool(messages: Option<&ToolMessage>) -> ToolSpec {
    let tool = ResponsesApiTool {
        name: NEW_CONTEXT_WINDOW_TOOL_NAME.to_string(),
        description: "Start a summary-free context window to continue unfinished work or switch to a new task cleanly. Persist current task state and reset at clean boundaries (phase changes such as discovery to implementation or verification, after dead-end debugging, or when switching tasks) whenever dropping stale context helps, not only near the window limit. Batch task-state updates ahead of this call in the same checkpoint. Pass reload.sources with any immediately needed guidance and targeted file line ranges for the next step (omitted reload reuses the retained selection; sources:[] clears it for an unrelated task switch; do not clear context with sources:[] for a brief follow-up question on the same thread when substantial context remains). Sources are read before inference after this and later manual or automatic resets. Environment state is unchanged.".to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            BTreeMap::from([("reload".to_string(), JsonSchema::object(
                BTreeMap::from([("sources".to_string(), JsonSchema::array(
                    JsonSchema::string(None),
                    Some("Source references to reacquire (see ### Source references).".to_string()),
                ))]),
                Some(vec!["sources".to_string()]),
                Some(false.into()),
            ))]),
            None,
            Some(false.into()),
        ),
        output_schema: None,
    };
    ToolSpec::Function(with_catalog_tool_message(tool, messages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_context_spec_points_to_shared_source_references() {
        let ToolSpec::Function(tool) = create_new_context_window_tool(None) else {
            panic!("expected function tool");
        };
        assert!(tool.description.contains("targeted file line ranges"));
        assert!(tool.description.contains("when switching tasks"));
        assert!(
            tool.description
                .contains("sources:[] clears it for an unrelated task switch")
        );
        assert!(
            tool.description
                .contains("do not clear context with sources:[] for a brief follow-up question")
        );
        let reload = tool
            .parameters
            .properties
            .as_ref()
            .expect("parameters properties")
            .get("reload")
            .expect("reload property");
        let sources = reload
            .properties
            .as_ref()
            .expect("reload properties")
            .get("sources")
            .expect("sources property");
        assert!(
            sources
                .description
                .as_deref()
                .is_some_and(|text| text.contains("### Source references"))
        );
    }
}
