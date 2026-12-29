use crate::context::BaseInstructionsFragment;
use crate::context::TokenBudgetReminder;
use crate::context::is_selected_skill_context;
use crate::context_manager::ContextManager;
use crate::context_manager::estimate_item_token_count_with_audio;
use crate::event_mapping::is_contextual_user_message;
use codex_app_server_protocol::ContextBreakdownCategory;
use codex_app_server_protocol::ContextBreakdownCategoryId;
use codex_app_server_protocol::ContextBreakdownItem;
use codex_app_server_protocol::ThreadContextReadResponse;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::openai_models::ReasoningEffort;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::approx_tokens_from_byte_count_i64;
use codex_utils_string::serialized_json_bytes;
use std::collections::BTreeMap;

pub(crate) const USAGE_NOTICE_PERCENT: i64 = 50;
const MAX_ITEMIZED_ENTRIES: usize = 20;

pub(crate) struct ContextBreakdownInput<'a> {
    pub(crate) thread_id: String,
    pub(crate) model: Option<String>,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
    pub(crate) active_context_tokens: i64,
    pub(crate) context_window: Option<i64>,
    pub(crate) auto_compact_limit: Option<i64>,
    pub(crate) base_instructions: &'a BaseInstructions,
    pub(crate) history: &'a ContextManager,
}

const ACTIVE_CATEGORIES: [(ContextBreakdownCategoryId, &str); 8] = [
    (
        ContextBreakdownCategoryId::SystemInstructions,
        "System prompt & instructions",
    ),
    (ContextBreakdownCategoryId::SystemTools, "System tools"),
    (ContextBreakdownCategoryId::McpTools, "MCP tools"),
    (ContextBreakdownCategoryId::Skills, "Loaded skills"),
    (ContextBreakdownCategoryId::UserMessages, "User messages"),
    (
        ContextBreakdownCategoryId::AgentResponses,
        "Agent responses",
    ),
    (
        ContextBreakdownCategoryId::ToolActivity,
        "Tool calls & outputs",
    ),
    (
        ContextBreakdownCategoryId::RuntimeNotices,
        "Notices & subagents",
    ),
];

fn category_index(id: ContextBreakdownCategoryId) -> usize {
    match id {
        ContextBreakdownCategoryId::SystemInstructions => 0,
        ContextBreakdownCategoryId::SystemTools => 1,
        ContextBreakdownCategoryId::McpTools => 2,
        ContextBreakdownCategoryId::Skills => 3,
        ContextBreakdownCategoryId::UserMessages => 4,
        ContextBreakdownCategoryId::AgentResponses => 5,
        ContextBreakdownCategoryId::ToolActivity => 6,
        ContextBreakdownCategoryId::RuntimeNotices => 7,
        ContextBreakdownCategoryId::FreeSpace => 8,
    }
}

pub(crate) fn build_context_breakdown(
    input: ContextBreakdownInput<'_>,
) -> ThreadContextReadResponse {
    let mut raw_buckets = [0i64; 8];
    let mut skill_tokens: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
    let mut mcp_server_tokens: BTreeMap<String, i64> = BTreeMap::new();
    let mut source_tokens: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();

    let has_recorded_instructions = input.history.has_tool_declarations()
        || input
            .history
            .raw_items()
            .any(|item| BaseInstructionsFragment::text_from_item(item).is_some());
    if !has_recorded_instructions && !input.base_instructions.text.is_empty() {
        let base_tokens =
            i64::try_from(approx_token_count(&input.base_instructions.text)).unwrap_or(i64::MAX);
        raw_buckets[category_index(ContextBreakdownCategoryId::SystemInstructions)] = raw_buckets
            [category_index(ContextBreakdownCategoryId::SystemInstructions)]
        .saturating_add(base_tokens);
    }

    for envelope in input.history.annotated_items() {
        let item = &envelope.item;
        if let ResponseItem::AdditionalTools { tools, .. } = item {
            for tool in tools.iter() {
                let bytes =
                    i64::try_from(serialized_json_bytes(tool).unwrap_or(0)).unwrap_or(i64::MAX);
                let tokens = approx_tokens_from_byte_count_i64(bytes);
                if let Some(server) = extract_mcp_server_name(tool) {
                    raw_buckets[category_index(ContextBreakdownCategoryId::McpTools)] = raw_buckets
                        [category_index(ContextBreakdownCategoryId::McpTools)]
                    .saturating_add(tokens);
                    *mcp_server_tokens.entry(server).or_insert(0) += tokens;
                } else {
                    raw_buckets[category_index(ContextBreakdownCategoryId::SystemTools)] =
                        raw_buckets[category_index(ContextBreakdownCategoryId::SystemTools)]
                            .saturating_add(tokens);
                }
            }
            continue;
        }

        let item_tokens =
            estimate_item_token_count_with_audio(item, &input.history.file_audio_durations);
        if item_tokens <= 0 {
            continue;
        }

        let category = classify_envelope(envelope);
        raw_buckets[category_index(category)] =
            raw_buckets[category_index(category)].saturating_add(item_tokens);

        match category {
            ContextBreakdownCategoryId::Skills => {
                if let ResponseItem::Message { content, .. } = item {
                    let (name, path) = extract_skill_metadata(content);
                    *skill_tokens.entry((name, path)).or_insert(0) += item_tokens;
                }
            }
            ContextBreakdownCategoryId::UserMessages => {
                if let Some((name, path)) = extract_source_metadata(envelope) {
                    *source_tokens.entry((name, path)).or_insert(0) += item_tokens;
                }
            }
            _ => {}
        }
    }

    let raw_total: i64 = raw_buckets.iter().copied().fold(0i64, i64::saturating_add);
    let estimated = input.active_context_tokens <= 0
        || input
            .history
            .token_info()
            .is_some_and(|info| info.last_usage_estimated);
    let (scaled_buckets, used_tokens, scale_num, scale_den) = if input.active_context_tokens > 0 {
        if raw_total > 0 {
            let scaled = scale_buckets_exact(&raw_buckets, input.active_context_tokens);
            (
                scaled,
                input.active_context_tokens,
                input.active_context_tokens,
                raw_total,
            )
        } else {
            let mut fallback = [0i64; 8];
            fallback[category_index(ContextBreakdownCategoryId::SystemInstructions)] =
                input.active_context_tokens;
            (fallback, input.active_context_tokens, 1, 1)
        }
    } else {
        (raw_buckets, raw_total, 1, 1)
    };

    let mut categories = Vec::with_capacity(ACTIVE_CATEGORIES.len() + 1);
    for (idx, (id, label)) in ACTIVE_CATEGORIES.iter().enumerate() {
        let tokens = scaled_buckets[idx];
        if tokens > 0 {
            categories.push(ContextBreakdownCategory {
                id: *id,
                label: (*label).to_string(),
                tokens,
            });
        }
    }

    if let Some(window) = input.context_window.filter(|w| *w > 0) {
        let free_space = window.saturating_sub(used_tokens).max(0);
        categories.push(ContextBreakdownCategory {
            id: ContextBreakdownCategoryId::FreeSpace,
            label: "Free space".to_string(),
            tokens: free_space,
        });
    }

    let skills = finalize_items(skill_tokens, scale_num, scale_den);
    let mcp_servers = finalize_items(
        mcp_server_tokens
            .into_iter()
            .map(|(name, tokens)| ((name, None), tokens))
            .collect(),
        scale_num,
        scale_den,
    );
    let sources = finalize_items(source_tokens, scale_num, scale_den);

    ThreadContextReadResponse {
        thread_id: input.thread_id,
        model: input.model,
        reasoning_effort: input.reasoning_effort,
        used_tokens,
        context_window: input.context_window.filter(|w| *w > 0),
        auto_compact_limit: input.auto_compact_limit.filter(|l| *l > 0),
        usage_notice_percent: USAGE_NOTICE_PERCENT,
        estimated,
        categories,
        skills,
        mcp_servers,
        sources,
    }
}

fn classify_envelope(envelope: &codex_history::ResponseItemEnvelope) -> ContextBreakdownCategoryId {
    if let Some(meta) = envelope.metadata.as_ref()
        && (meta.agent_mail.is_some() || meta.background_terminal_notice)
    {
        return ContextBreakdownCategoryId::RuntimeNotices;
    }

    match &envelope.item {
        ResponseItem::AdditionalTools { .. } => ContextBreakdownCategoryId::SystemTools,
        ResponseItem::AgentMessage { .. } => ContextBreakdownCategoryId::RuntimeNotices,
        ResponseItem::Message {
            role,
            content,
            internal_chat_message_metadata_passthrough,
            ..
        } => match role.as_str() {
            "system" => ContextBreakdownCategoryId::SystemInstructions,
            "developer" => {
                let is_usage_notice = internal_chat_message_metadata_passthrough
                    .as_ref()
                    .and_then(|meta| meta.content_item_kinds.as_ref())
                    .is_some_and(|kinds| {
                        kinds
                            .iter()
                            .any(|kind| kind.0.starts_with(TokenBudgetReminder::USAGE_KIND_PREFIX))
                    });
                if is_usage_notice {
                    return ContextBreakdownCategoryId::RuntimeNotices;
                }
                if let Some(prefix) = first_text_trimmed(content) {
                    if starts_with_any_ci(
                        prefix,
                        &[
                            "<token_budget>",
                            "<context_window>",
                            "<rollout_budget>",
                            "<subagent_notification>",
                        ],
                    ) {
                        return ContextBreakdownCategoryId::RuntimeNotices;
                    }
                    if starts_with_any_ci(prefix, &["<mcp_tools>"]) {
                        return ContextBreakdownCategoryId::McpTools;
                    }
                }
                ContextBreakdownCategoryId::SystemInstructions
            }
            "assistant" => ContextBreakdownCategoryId::AgentResponses,
            "user" => {
                if is_selected_skill_context(&envelope.item) || contains_skill_tag(content) {
                    return ContextBreakdownCategoryId::Skills;
                }
                if is_contextual_user_message(&envelope.item) {
                    if let Some(prefix) = first_text_trimmed(content) {
                        if starts_with_any_ci(
                            prefix,
                            &[
                                "<user_instructions>",
                                "# agents.md",
                                "<environment_context>",
                                "<collaboration_mode>",
                                "<permissions instructions>",
                                "<skills_instructions>",
                                "<plugins_instructions>",
                                "<git_attribution>",
                                "<personality_spec>",
                                "<multi_agent_mode>",
                                "<multi_agent_role>",
                                "<environments_instructions>",
                            ],
                        ) {
                            return ContextBreakdownCategoryId::SystemInstructions;
                        }
                        if starts_with_any_ci(prefix, &["<mcp_tools>"]) {
                            return ContextBreakdownCategoryId::McpTools;
                        }
                    }
                    return ContextBreakdownCategoryId::RuntimeNotices;
                }
                ContextBreakdownCategoryId::UserMessages
            }
            _ => ContextBreakdownCategoryId::RuntimeNotices,
        },
        ResponseItem::Reasoning { .. }
        | ResponseItem::Compaction { .. }
        | ResponseItem::ContextCompaction { .. } => ContextBreakdownCategoryId::AgentResponses,
        ResponseItem::FunctionCall { .. }
        | ResponseItem::FunctionCallOutput { .. }
        | ResponseItem::CustomToolCall { .. }
        | ResponseItem::CustomToolCallOutput { .. }
        | ResponseItem::LocalShellCall { .. }
        | ResponseItem::WebSearchCall { .. }
        | ResponseItem::ImageGenerationCall { .. }
        | ResponseItem::ToolSearchCall { .. }
        | ResponseItem::ToolSearchOutput { .. } => ContextBreakdownCategoryId::ToolActivity,
        ResponseItem::ConfigurationUpdate { .. }
        | ResponseItem::CompactionTrigger { .. }
        | ResponseItem::Other => ContextBreakdownCategoryId::RuntimeNotices,
    }
}

fn first_text_trimmed(content: &[ContentItem]) -> Option<&str> {
    content.iter().find_map(|item| match item {
        ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
            let trimmed = text.trim_start();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        _ => None,
    })
}

fn starts_with_any_ci(haystack: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        haystack
            .get(..prefix.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
    })
}

fn contains_skill_tag(content: &[ContentItem]) -> bool {
    content.iter().any(|item| match item {
        ContentItem::InputText { text } => text.trim_start().starts_with("<skill>"),
        _ => false,
    })
}

fn extract_mcp_server_name(tool: &serde_json::Value) -> Option<String> {
    let name = tool
        .get("name")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            tool.get("function")
                .and_then(|f| f.get("name"))
                .and_then(serde_json::Value::as_str)
        })?;
    let rest = name.strip_prefix("mcp__")?;
    let server = rest.split("__").next().unwrap_or(rest);
    (!server.is_empty()).then(|| server.to_string())
}

fn extract_xml_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    let value = text[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn extract_skill_metadata(content: &[ContentItem]) -> (String, Option<String>) {
    for item in content {
        if let ContentItem::InputText { text } = item
            && let Some(name) = extract_xml_tag(text, "name")
        {
            let path = extract_xml_tag(text, "path");
            return (name, path);
        }
    }
    ("skill".to_string(), None)
}

fn extract_source_metadata(
    envelope: &codex_history::ResponseItemEnvelope,
) -> Option<(String, Option<String>)> {
    if let Some(acq) = envelope
        .metadata
        .as_ref()
        .and_then(|m| m.source_acquisition.as_ref())
    {
        return Some((format!("{acq:?}"), None));
    }
    if let ResponseItem::Message { content, .. } = &envelope.item {
        for item in content {
            match item {
                ContentItem::InputImage { .. } => {
                    return Some(("Attached image".to_string(), None));
                }
                ContentItem::InputVideoReference { .. } => {
                    return Some(("Attached video".into(), None));
                }
                ContentItem::InputAudio { .. } => {
                    return Some(("Attached audio".to_string(), None));
                }
                _ => {}
            }
        }
    }
    None
}

fn scale_buckets_exact(raw: &[i64; 8], target_total: i64) -> [i64; 8] {
    let raw_sum: i128 = raw.iter().map(|&v| i128::from(v.max(0))).sum();
    if raw_sum <= 0 || target_total <= 0 {
        return [0i64; 8];
    }
    let target = i128::from(target_total);
    let mut scaled = [0i64; 8];
    let mut remainders = [(0usize, 0i128); 8];
    let mut assigned = 0i128;

    for (idx, &value) in raw.iter().enumerate() {
        let v = i128::from(value.max(0));
        let num = v * target;
        let floor = num / raw_sum;
        let rem = num % raw_sum;
        scaled[idx] = floor as i64;
        remainders[idx] = (idx, rem);
        assigned += floor;
    }

    let mut deficit = (target - assigned).max(0) as usize;
    remainders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for &(idx, rem) in &remainders {
        if deficit == 0 {
            break;
        }
        if rem > 0 || raw[idx] > 0 {
            scaled[idx] = scaled[idx].saturating_add(1);
            deficit -= 1;
        }
    }
    scaled
}

fn finalize_items(
    raw: BTreeMap<(String, Option<String>), i64>,
    scale_num: i64,
    scale_den: i64,
) -> Vec<ContextBreakdownItem> {
    let mut items: Vec<ContextBreakdownItem> = raw
        .into_iter()
        .filter_map(|((name, path), tokens)| {
            if tokens <= 0 {
                return None;
            }
            let scaled = if scale_den > 0 && scale_num != scale_den {
                ((i128::from(tokens) * i128::from(scale_num) + i128::from(scale_den) / 2)
                    / i128::from(scale_den)) as i64
            } else {
                tokens
            };
            (scaled > 0).then_some(ContextBreakdownItem {
                name,
                path,
                tokens: scaled,
            })
        })
        .collect();
    items.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    items.truncate(MAX_ITEMIZED_ENTRIES);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_thread_context_ids::ThreadContextIds;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;

    #[test]
    fn empty_history_estimates_base_instructions_and_free_space() {
        let history = ContextManager::new(ThreadContextIds::for_thread(), None);
        let base = BaseInstructions {
            text: "You are a helpful coding assistant.".repeat(20),
            provenance: None,
        };
        let resp = build_context_breakdown(ContextBreakdownInput {
            thread_id: "thr-1".to_string(),
            model: Some("gpt-5.4".to_string()),
            reasoning_effort: Some(ReasoningEffort::High),
            active_context_tokens: 0,
            context_window: Some(200_000),
            auto_compact_limit: Some(180_000),
            base_instructions: &base,
            history: &history,
        });

        assert!(resp.estimated);
        assert!(resp.used_tokens > 0);
        assert_eq!(resp.usage_notice_percent, 50);
        assert_eq!(resp.categories.len(), 2);
        assert_eq!(
            resp.categories[0].id,
            ContextBreakdownCategoryId::SystemInstructions
        );
        assert_eq!(resp.categories[1].id, ContextBreakdownCategoryId::FreeSpace);
        assert_eq!(
            resp.categories[0].tokens + resp.categories[1].tokens,
            200_000
        );
    }

    #[test]
    fn normalizes_categories_to_provider_total_and_itemizes_skills_and_mcp() {
        let mut history = ContextManager::new(ThreadContextIds::for_thread(), None);
        let tools: Arc<[serde_json::Value]> = Arc::from([
            serde_json::json!({"type": "function", "name": "exec_command", "description": "run shell"}),
            serde_json::json!({"type": "function", "name": "mcp__github__list_issues", "description": "list github issues"}),
        ]);
        history.replace(vec![
            ResponseItem::AdditionalTools {
                id: None,
                role: "developer".to_string(),
                tools,
            },
            ResponseItem::Message {
                id: None,
                role: "user".to_string(),
                content: vec![ContentItem::InputText {
                    text: "<skill>\n<name>rust-review</name>\n<path>/skills/rust-review/SKILL.md</path>\nAlways check clippy.\n</skill>".to_string(),
                }],
                phase: None,
                encrypted_content: None,
                status: None,
                internal_chat_message_metadata_passthrough: None,
            },
            ResponseItem::Message {
                id: None,
                role: "user".to_string(),
                content: vec![ContentItem::InputText {
                    text: "Please inspect the context breakdown.".to_string(),
                }],
                phase: None,
                encrypted_content: None,
                status: None,
                internal_chat_message_metadata_passthrough: None,
            },
            ResponseItem::Message {
                id: None,
                role: "assistant".to_string(),
                content: vec![ContentItem::OutputText {
                    text: "Looking into it now.".to_string(),
                    annotations: None,
                    logprobs: None,
                }],
                phase: None,
                encrypted_content: None,
                status: None,
                internal_chat_message_metadata_passthrough: None,
            },
        ]);

        let base = BaseInstructions::default();
        let resp = build_context_breakdown(ContextBreakdownInput {
            thread_id: "thr-2".to_string(),
            model: Some("claude-opus-4-6".to_string()),
            reasoning_effort: None,
            active_context_tokens: 10_000,
            context_window: Some(100_000),
            auto_compact_limit: Some(80_000),
            base_instructions: &base,
            history: &history,
        });

        assert!(!resp.estimated);
        assert_eq!(resp.used_tokens, 10_000);
        let active_sum: i64 = resp
            .categories
            .iter()
            .filter(|c| c.id != ContextBreakdownCategoryId::FreeSpace)
            .map(|c| c.tokens)
            .sum();
        assert_eq!(active_sum, 10_000);
        let free = resp
            .categories
            .iter()
            .find(|c| c.id == ContextBreakdownCategoryId::FreeSpace)
            .expect("free space category");
        assert_eq!(free.tokens, 90_000);
        assert_eq!(resp.skills.len(), 1);
        assert_eq!(resp.skills[0].name, "rust-review");
        assert_eq!(
            resp.skills[0].path.as_deref(),
            Some("/skills/rust-review/SKILL.md")
        );
        assert_eq!(resp.mcp_servers.len(), 1);
        assert_eq!(resp.mcp_servers[0].name, "github");
    }
}
