//! Tests catalog exec template rendering and runtime description composition.

use super::CodeModeToolKind;
use super::DEFERRED_NESTED_TOOLS_GUIDANCE;
use super::DeferredToolDiscovery;
use super::FS_DESCRIPTION;
use super::ImageDetailVisibility;
use super::LEGACY_IMAGE_HELPER_DESCRIPTION;
use super::MCP_TYPESCRIPT_PREAMBLE;
use super::ToolDefinition;
use super::UNIFIED_IMAGE_HELPER_DESCRIPTION;
use super::build_exec_tool_description_and_definitions;
use codex_protocol::ToolName;
use codex_protocol::openai_models::CodeModeToolMessages;
use codex_protocol::openai_models::ToolMessage;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn exec_override_renders_only_known_literal_placeholders() {
    for (image_detail_visibility, image_helper) in [
        (
            ImageDetailVisibility::Visible,
            LEGACY_IMAGE_HELPER_DESCRIPTION,
        ),
        (
            ImageDetailVisibility::Hidden,
            UNIFIED_IMAGE_HELPER_DESCRIPTION,
        ),
    ] {
        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &[],
            &BTreeMap::new(),
            /*default_exec_yield_time_ms*/ 4567,
            image_detail_visibility,
            DeferredToolDiscovery::Catalog,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            Some(&CodeModeToolMessages {
                exec: Some(ToolMessage {
                    description: Some(" \nDefaults to 10000 ms. {{ default_exec_yield_time_ms }} ms.\n{{ image_helper }}\n{{ unknown }} {{default_exec_yield_time_ms}}\t ".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );

        assert_eq!(
            description,
            format!(
                " \nDefaults to 10000 ms. 4567 ms.\n{image_helper}\n{{{{ unknown }}}} {{{{default_exec_yield_time_ms}}}}\t \n\n{FS_DESCRIPTION}\n\n{DEFERRED_NESTED_TOOLS_GUIDANCE}\n\nShared MCP Types:\n```ts\n{MCP_TYPESCRIPT_PREAMBLE}\n```"
            ),
        );
    }
}

#[test]
fn exec_override_preserves_empty_and_whitespace_only_text() {
    for description_override in ["", " \n\t "] {
        assert_eq!(
            build_exec_tool_description_and_definitions(
                &[],
                &[],
                &BTreeMap::new(),
                crate::DEFAULT_EXEC_YIELD_TIME_MS,
                ImageDetailVisibility::Visible,
                DeferredToolDiscovery::Catalog,
                /*incremental_exec_enabled*/ false,
                crate::ToolCatalogFormat::Legacy,
                Some(&CodeModeToolMessages {
                    exec: Some(ToolMessage {
                        description: Some(description_override.to_string()),
                        ..Default::default()
                    }),
                    deferred_nested_tools_guidance: Some(
                        "No deferred tools; omit this.".to_string()
                    ),
                    mcp_typescript_preamble: Some("No MCP tools; omit this.".to_string()),
                    ..Default::default()
                }),
            )
            .0,
            [
                description_override,
                FS_DESCRIPTION,
                "No deferred tools; omit this.",
                "Shared MCP Types:\n```ts\nNo MCP tools; omit this.\n```",
            ]
            .into_iter()
            .filter(|section| !section.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        );
    }
}

#[test]
fn exec_override_preserves_runtime_sections() {
    let enabled_tools = [ToolDefinition {
        name: "alpha".to_string(),
        tool_name: ToolName::plain("alpha"),
        description: "First tool".to_string(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: None,
    }];
    let deferred_tools = [ToolDefinition {
        name: "mcp__sample__beta".to_string(),
        tool_name: ToolName::namespaced("mcp__sample__", "beta"),
        description: "Deferred tool".to_string(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: Some(json!({
            "type": "object",
            "properties": {
                "content": { "type": "array", "items": { "type": "object" } },
                "isError": { "type": "boolean" },
                "_meta": { "type": "object" }
            }
        })),
    }];
    let declaration = "### `alpha`\nFirst tool\n\nexec tool declaration:\n```ts\ndeclare const tools: { alpha(args: unknown): Promise<unknown>; };\n```";
    let deferred_section = "### Deferred tools\n- `tools.mcp__sample__beta`: Deferred tool";
    for (guidance, preamble, expected) in [
        (
            Some(""),
            Some(""),
            format!("{FS_DESCRIPTION}\n\n{declaration}\n\n{deferred_section}"),
        ),
        (
            None,
            Some(""),
            format!(
                "{FS_DESCRIPTION}\n\n{DEFERRED_NESTED_TOOLS_GUIDANCE}\n\n{declaration}\n\n{deferred_section}"
            ),
        ),
        (
            Some(""),
            None,
            format!(
                "{FS_DESCRIPTION}\n\nShared MCP Types:\n```ts\n{MCP_TYPESCRIPT_PREAMBLE}\n```\n\n{declaration}\n\n{deferred_section}"
            ),
        ),
        (
            Some("  {{ image_helper }}\n"),
            Some("  {{ default_exec_yield_time_ms }}\n"),
            format!(
                "{FS_DESCRIPTION}\n\n  {{{{ image_helper }}}}\n\n\nShared MCP Types:\n```ts\n  {{{{ default_exec_yield_time_ms }}}}\n\n```\n\n{declaration}\n\n{deferred_section}"
            ),
        ),
    ] {
        assert_eq!(
            build_exec_tool_description_and_definitions(
                &enabled_tools,
                &deferred_tools,
                &BTreeMap::new(),
                crate::DEFAULT_EXEC_YIELD_TIME_MS,
                ImageDetailVisibility::Visible,
                DeferredToolDiscovery::Catalog,
                /*incremental_exec_enabled*/ false,
                crate::ToolCatalogFormat::Legacy,
                Some(&CodeModeToolMessages {
                    exec: Some(ToolMessage {
                        description: Some(String::new()),
                        ..Default::default()
                    }),
                    deferred_nested_tools_guidance: guidance.map(str::to_string),
                    mcp_typescript_preamble: preamble.map(str::to_string),
                    ..Default::default()
                }),
            )
            .0,
            expected,
        );
    }
}

#[test]
fn ranked_search_guidance_honors_overrides() {
    let deferred_tools = [ToolDefinition {
        name: "deferred_tool".to_string(),
        tool_name: ToolName::plain("deferred_tool"),
        description: "Deferred tool".to_string(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: None,
    }];
    let deferred_section = "### Deferred tools\n- `tools.deferred_tool`: Deferred tool";
    for (guidance, expected) in [
        (None, DEFERRED_NESTED_TOOLS_GUIDANCE),
        (Some(""), ""),
        (Some("Catalog discovery."), "Catalog discovery."),
    ] {
        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &deferred_tools,
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            DeferredToolDiscovery::RankedSearch,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            Some(&CodeModeToolMessages {
                exec: Some(ToolMessage {
                    description: Some(String::new()),
                    ..Default::default()
                }),
                deferred_nested_tools_guidance: guidance.map(str::to_string),
                mcp_typescript_preamble: Some(String::new()),
                ..Default::default()
            }),
        );
        let expected = [FS_DESCRIPTION, expected, deferred_section]
            .into_iter()
            .filter(|section| !section.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(description, expected);
    }
}

#[test]
fn mcp_types_stay_stable_when_a_deferred_tool_changes_its_output_schema() {
    let mut tool = ToolDefinition {
        name: "sample".to_string(),
        tool_name: ToolName::plain("sample"),
        description: "Deferred tool".to_string(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: None,
    };
    let render = |tool: &ToolDefinition, preamble: Option<&str>| {
        build_exec_tool_description_and_definitions(
            &[],
            std::slice::from_ref(tool),
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            DeferredToolDiscovery::Catalog,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            Some(&CodeModeToolMessages {
                mcp_typescript_preamble: preamble.map(str::to_string),
                ..Default::default()
            }),
        )
        .0
    };
    // Keep one deferred tool throughout to isolate this from the independent
    // discovery guidance transition when the entire deferred catalog empties.
    for preamble in [None, Some("type CustomMcpResult = string;"), Some("")] {
        tool.output_schema = None;
        let before = render(&tool, preamble);
        tool.output_schema = Some(json!({
            "type": "object",
            "properties": {
                "content": { "type": "array", "items": { "type": "object" } },
                "isError": { "type": "boolean" },
                "_meta": { "type": "object" }
            }
        }));
        assert_eq!(before, render(&tool, preamble));
    }
}

#[test]
fn nested_guidance_survives_catalog_changes_and_respects_overrides() {
    let deferred_tools = [ToolDefinition {
        name: "deferred_echo".to_string(),
        tool_name: ToolName::plain("deferred_echo"),
        description: "Echo a value.".to_string(),
        kind: CodeModeToolKind::Function,
        input_schema: None,
        pauses_cell_deadline: false,
        signature: None,
        input_schema_max_bytes: None,
        output_schema: None,
    }];
    let render = |tools: &[ToolDefinition], guidance: Option<&str>| {
        build_exec_tool_description_and_definitions(
            &[],
            tools,
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            DeferredToolDiscovery::Catalog,
            /*incremental_exec_enabled*/ false,
            crate::ToolCatalogFormat::Legacy,
            Some(&CodeModeToolMessages {
                exec: Some(ToolMessage {
                    description: Some(String::new()),
                    ..Default::default()
                }),
                deferred_nested_tools_guidance: guidance.map(str::to_string),
                mcp_typescript_preamble: Some(String::new()),
                ..Default::default()
            }),
        )
        .0
    };
    let deferred_section = "### Deferred tools\n- `tools.deferred_echo`: Echo a value.";
    for (guidance, expected) in [
        (None, DEFERRED_NESTED_TOOLS_GUIDANCE),
        (Some("Catalog discovery."), "Catalog discovery."),
        (Some(""), ""),
    ] {
        let prompt = render(&[], guidance);
        let expected_empty = [FS_DESCRIPTION, expected]
            .into_iter()
            .filter(|section| !section.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(prompt, expected_empty);
        let expected_with_deferred = [FS_DESCRIPTION, expected, deferred_section]
            .into_iter()
            .filter(|section| !section.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(render(&deferred_tools, guidance), expected_with_deferred);
    }
    assert!(DEFERRED_NESTED_TOOLS_GUIDANCE.contains("Tool availability can change between calls"));
}

#[test]
fn exec_catalog_guidance_matches_the_selected_format() {
    let catalog_guidance = |format| {
        let (description, _) = build_exec_tool_description_and_definitions(
            &[],
            &[],
            &BTreeMap::new(),
            crate::DEFAULT_EXEC_YIELD_TIME_MS,
            ImageDetailVisibility::Visible,
            DeferredToolDiscovery::Catalog,
            /*incremental_exec_enabled*/ false,
            format,
            /*messages*/ None,
        );
        description
            .lines()
            .filter(|line| line.starts_with("- `ALL_TOOLS`") || line.starts_with("To find one,"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    insta::assert_snapshot!(catalog_guidance(crate::ToolCatalogFormat::Legacy), @r"
    - `ALL_TOOLS`: metadata for the enabled nested tools as `{ name, description }` entries.
    To find one, filter `ALL_TOOLS` by `name` and `description`.
    ");
    insta::assert_snapshot!(catalog_guidance(crate::ToolCatalogFormat::Structured), @r"
    - `ALL_TOOLS`: metadata for the enabled nested tools as `{ name, description, signature }` entries.
    To find one, filter `ALL_TOOLS` by `name` and `description`.
    ");
}

#[test]
fn structured_catalog_guidance_accompanies_custom_exec_descriptions() {
    let (description, _) = build_exec_tool_description_and_definitions(
        &[],
        &[],
        &BTreeMap::new(),
        crate::DEFAULT_EXEC_YIELD_TIME_MS,
        ImageDetailVisibility::Visible,
        DeferredToolDiscovery::Catalog,
        /*incremental_exec_enabled*/ false,
        crate::ToolCatalogFormat::Structured,
        Some(&CodeModeToolMessages {
            exec: Some(ToolMessage {
                description: Some("Custom execution guidance.".into()),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    assert!(description.starts_with("Custom execution guidance.\n\n"));
    assert!(description.contains("{ name, description, signature }"));
    assert!(description.contains(DEFERRED_NESTED_TOOLS_GUIDANCE));
}
