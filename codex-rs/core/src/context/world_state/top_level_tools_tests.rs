//! Catalog diffs preserve unchanged definitions, including tools inside namespaces.

use super::*;
use crate::context::world_state::test_support::render_section_cases;
use crate::context_manager::updates::merge_world_state_updates;
use codex_code_mode::ExecDefinition;
use codex_models_manager::model_info::model_info_from_slug;
use codex_prompts::ResolvedModelMessages;
use pretty_assertions::assert_eq;
use serde_json::json;

impl TopLevelToolsState {
    fn new(messages: ResolvedIncrementalToolMessages, definitions: Vec<Value>) -> Result<Self> {
        let declarations = ToolDeclarations::new(Arc::from([]), definitions)?;
        Ok(Self {
            messages,
            declarations: Arc::new(declarations),
            tool_router: None,
            code_mode_available: false,
            incremental_exec_tools: false,
            exec_definitions: None,
        })
    }

    fn with_tool_router(mut self, router: Arc<ToolRouter>, code_mode_available: bool) -> Self {
        self.tool_router = Some(router);
        self.code_mode_available = code_mode_available;
        self
    }

    fn with_incremental_exec_tools(
        mut self,
        exec_definitions: Option<Arc<Vec<ExecDefinition>>>,
    ) -> Self {
        self.incremental_exec_tools = true;
        self.exec_definitions = exec_definitions;
        self
    }
}

#[test]
fn reuse_requires_the_same_ordered_tool_specs_within_a_turn() {
    let turn = ExtensionData::new("turn");
    let search = |parameters| ToolSpec::ToolSearch {
        execution: "client".into(),
        description: "Search tools.".into(),
        parameters,
    };
    let namespace = ToolSpec::Namespace(codex_tools::ResponsesApiNamespace {
        name: "files".into(),
        description: "File tools.".into(),
        tools: vec![],
    });
    let original = search(codex_tools::JsonSchema::default());
    let specs = [original.clone(), namespace.clone()];
    let first = ToolDeclarations::for_specs(Arc::from(specs.clone()), &turn).unwrap();
    let same = ToolDeclarations::for_specs(Arc::from(specs.clone()), &turn).unwrap();
    assert!(Arc::ptr_eq(&first, &same));
    let other =
        ToolDeclarations::for_specs(Arc::from(specs), &ExtensionData::new("other")).unwrap();
    assert!(!Arc::ptr_eq(&first, &other));

    let reversed =
        ToolDeclarations::for_specs(Arc::from([namespace.clone(), original]), &turn).unwrap();
    assert_eq!(
        reversed.definitions,
        first.definitions.iter().rev().cloned().collect::<Vec<_>>()
    );

    let changed = search(codex_tools::JsonSchema::string(/*description*/ None));
    let updated =
        ToolDeclarations::for_specs(Arc::from([namespace.clone(), changed]), &turn).unwrap();
    assert_ne!(updated.hashes, reversed.hashes);
    assert!(ToolDeclarations::for_specs(Arc::from([namespace.clone(), namespace]), &turn).is_err());
    let restored = ToolDeclarations::for_specs(Arc::clone(&updated.specs), &turn).unwrap();
    assert!(Arc::ptr_eq(&updated, &restored));
}

fn declaration(name: &str) -> Value {
    json!({"type": "function", "name": name, "description": "Look up a value.",
        "parameters": {"type": "object", "properties": {}}})
}

fn item(tools: Vec<Value>) -> ResponseItem {
    ResponseItem::AdditionalTools {
        id: None,
        role: "developer".to_string(),
        tools: Arc::from(tools),
    }
}

fn namespace(name: &str, tools: Vec<Value>) -> Value {
    json!({"type": "namespace", "name": name, "description": "Tools.", "tools": tools})
}

fn exec_declaration(description: &str, grammar: &str) -> Value {
    json!({"type": "namespace", "name": "functions", "description": "",
        "tools": [{"type": "custom", "name": "exec", "description": description,
            "format": {"type": "grammar", "syntax": "lark", "definition": grammar}}]})
}

#[test]
fn snapshots_catalog_transitions() {
    use PreviousSectionState::Absent;
    use PreviousSectionState::Known;

    let search = json!({"type": "tool_search", "execution": "client",
        "description": "Search tools.",
        "parameters": {"type": "object", "properties": {}}});
    let web = json!({"type": "web_search", "external_web_access": true});
    let original =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![search.clone()]).unwrap();
    let mut changed = search;
    changed["parameters"]["properties"] = json!({"query": {"type": "string"}});
    let updated = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![changed, web.clone()],
    )
    .unwrap();
    let only_web = TopLevelToolsState::new(/*messages*/ Default::default(), vec![web]).unwrap();
    let empty = TopLevelToolsState::new(/*messages*/ Default::default(), Vec::new()).unwrap();

    insta::assert_snapshot!(render_section_cases(&[
        (Absent, Known(&original)),
        (Known(&original), Known(&original)),
        (Known(&original), Known(&updated)),
        (Known(&updated), Known(&only_web)),
        (Known(&only_web), Known(&empty)),
        (Known(&empty), Known(&original)),
    ]));
}

#[tokio::test]
async fn snapshots_namespace_transitions() {
    use PreviousSectionState::Absent;
    use PreviousSectionState::Known;

    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![
            namespace(
                "functions",
                vec![
                    declaration("unchanged"),
                    declaration("removed"),
                    declaration("changed"),
                ],
            ),
            namespace("other", vec![declaration("lookup")]),
        ],
    )
    .unwrap();
    let mut changed = declaration("changed");
    changed["parameters"]["properties"] = json!({"query": {"type": "string"}});
    let updated = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![
            namespace(
                "functions",
                vec![declaration("unchanged"), changed, declaration("added")],
            ),
            namespace("other", vec![declaration("lookup")]),
        ],
    )
    .unwrap();
    let only_other = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace("other", vec![declaration("lookup")])],
    )
    .unwrap();
    let only_functions = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace("functions", vec![declaration("unchanged")])],
    )
    .unwrap();
    let empty = TopLevelToolsState::new(/*messages*/ Default::default(), Vec::new()).unwrap();
    let restored = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace(
            "functions",
            vec![declaration("unchanged"), declaration("restored")],
        )],
    )
    .unwrap();

    insta::assert_snapshot!(render_section_cases(&[
        (Absent, Known(&original)),
        (Known(&original), Known(&original)),
        (Known(&original), Known(&updated)),
        (Known(&updated), Known(&only_other)),
        (Known(&only_other), Known(&original)),
        // A whole namespace and individual members can disappear in the same update.
        (Known(&updated), Known(&only_functions)),
        (Known(&updated), Known(&empty)),
        // An empty catalog is known state; do not repeat its removal notice.
        (Known(&empty), Known(&empty)),
        // Restoration declares both an old member and one that has never been available.
        (Known(&empty), Known(&restored)),
    ]));
}

#[test]
fn initial_catalog_preserves_order_and_unchanged_catalog_emits_nothing() {
    let definitions = vec![
        namespace("zebra", vec![declaration("lookup")]),
        namespace("alpha", vec![declaration("lookup")]),
        namespace("exec", vec![declaration("lookup")]),
    ];
    let state =
        TopLevelToolsState::new(/*messages*/ Default::default(), definitions.clone()).unwrap();
    let (snapshot, updates) = state.render_diff(PreviousSectionState::Absent);
    assert_eq!(
        merge_world_state_updates(updates),
        vec![item(definitions.clone())]
    );
    let (_, updates) = state.render_diff(PreviousSectionState::Unknown);
    assert_eq!(
        merge_world_state_updates(updates),
        vec![item(definitions.clone())]
    );
    let snapshot = snapshot.unwrap();
    let saved = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        saved
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![
            "alpha",
            "alpha.lookup",
            "exec",
            "exec.lookup",
            "zebra",
            "zebra.lookup"
        ]
    );
    let snapshot: TopLevelToolsSnapshot = serde_json::from_value(saved).unwrap();
    let (unchanged_snapshot, updates) = state.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(unchanged_snapshot, Some(snapshot.clone()));
    assert!(updates.is_empty());

    let reworded = TopLevelToolsState::new(
        ResolvedIncrementalToolMessages {
            tool_update_hint: "New wording".to_string(),
            removed_tools_header: "Removed".to_string(),
            ..Default::default()
        },
        definitions,
    )
    .unwrap();
    let (reworded_snapshot, updates) = reworded.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(reworded_snapshot, Some(snapshot));
    assert!(updates.is_empty());
}

#[test]
fn empty_catalog_is_persisted_and_can_add_tools_again() {
    let definitions = vec![namespace("functions", vec![declaration("lookup")])];
    let original =
        TopLevelToolsState::new(/*messages*/ Default::default(), definitions.clone()).unwrap();
    let previous = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let empty = TopLevelToolsState::new(/*messages*/ Default::default(), Vec::new()).unwrap();
    let (snapshot, updates) = empty.render_diff(PreviousSectionState::Known(&previous));
    assert_eq!(
        snapshot,
        Some(TopLevelToolsSnapshot::ToolsOnly(BTreeMap::new()))
    );
    assert_eq!(
        merge_world_state_updates(updates),
        vec![ContextualUserFragment::into(RemovedTools {
            messages: Default::default(),
            namespaces: vec!["functions".to_string()],
            ..Default::default()
        })]
    );
    let (_, updates) = original.render_diff(PreviousSectionState::Known(&snapshot.unwrap()));
    assert_eq!(
        merge_world_state_updates(updates),
        vec![
            ContextualUserFragment::into(IncrementalToolsUpdate(
                ResolvedIncrementalToolMessages::default().tool_update_hint
            )),
            item(definitions),
        ]
    );
}

#[test]
fn namespace_diff_contains_only_changed_and_added_tools() {
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![
            namespace(
                "functions",
                vec![
                    declaration("changed"),
                    declaration("unchanged"),
                    declaration("removed"),
                ],
            ),
            namespace("other", vec![declaration("changed")]),
        ],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let mut changed = declaration("changed");
    changed["parameters"]["properties"] = json!({"query": {"type": "string"}});
    let added = declaration("added");
    let current = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![
            namespace(
                "functions",
                vec![changed.clone(), declaration("unchanged"), added.clone()],
            ),
            namespace("other", vec![declaration("changed")]),
        ],
    )
    .unwrap();
    let (snapshot, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    let expected = namespace("functions", vec![changed, added]);
    assert_eq!(
        merge_world_state_updates(updates),
        vec![
            ContextualUserFragment::into(IncrementalToolsUpdate(
                ResolvedIncrementalToolMessages::default().tool_update_hint
            )),
            item(vec![expected]),
            ContextualUserFragment::into(RemovedTools {
                messages: Default::default(),
                tools: vec!["functions.removed".to_string()],
                ..Default::default()
            }),
        ]
    );
    assert!(
        current
            .render_diff(PreviousSectionState::Known(&snapshot.unwrap()))
            .1
            .is_empty()
    );
}

#[test]
fn enabling_incremental_exec_updates_reuses_unchanged_declaration_and_replaces_changed() {
    let exec_v1 = json!({
        "type": "namespace",
        "name": "functions",
        "description": "",
        "tools": [
            {"type": "custom", "name": "exec", "description": "catalog v1"}
        ]
    });
    let exec_v2 = json!({
        "type": "namespace",
        "name": "functions",
        "description": "",
        "tools": [
            {"type": "custom", "name": "exec", "description": "catalog v2"}
        ]
    });
    let entries_v1 = Arc::new(vec![ExecDefinition {
        key: "Tool: tools.a".to_string(),
        description: "### a\nFirst.".to_string(),
    }]);
    let entries_v2 = Arc::new(vec![ExecDefinition {
        key: "Tool: tools.a".to_string(),
        description: "### a\nSecond.".to_string(),
    }]);

    let baseline_state =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![exec_v1.clone()]).unwrap();
    let (baseline, _) = baseline_state.render_diff(PreviousSectionState::Absent);
    let baseline = baseline.unwrap();

    let unchanged = TopLevelToolsState::new(/*messages*/ Default::default(), vec![exec_v1])
        .unwrap()
        .with_incremental_exec_tools(Some(Arc::clone(&entries_v1)));
    let (reused_snapshot, updates) = unchanged.render_diff(PreviousSectionState::Known(&baseline));
    assert!(updates.is_empty());

    // Subsequent catalog changes emit incremental deltas against the recorded hashes.
    let delta_state =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![exec_v2.clone()])
            .unwrap()
            .with_incremental_exec_tools(Some(Arc::clone(&entries_v2)));
    let (_, delta_updates) =
        delta_state.render_diff(PreviousSectionState::Known(&reused_snapshot.unwrap()));
    assert_eq!(delta_updates.len(), 1);

    // Enabling incremental updates with a changed declaration replaces the full declaration.
    let changed =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![exec_v2.clone()])
            .unwrap()
            .with_incremental_exec_tools(Some(entries_v2));
    let (_, replace_updates) = changed.render_diff(PreviousSectionState::Known(&baseline));
    assert_eq!(
        merge_world_state_updates(replace_updates),
        vec![ResponseItem::AdditionalTools {
            id: None,
            role: "developer".to_string(),
            tools: Arc::from(vec![exec_v2]),
        }]
    );
}

#[test]
fn new_namespaces_share_one_notice_before_their_declarations() {
    let original = namespace("original", vec![declaration("lookup")]);
    let state =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![original.clone()]).unwrap();
    let previous = state.render_diff(PreviousSectionState::Absent).0.unwrap();
    let additions = vec![
        namespace("second", vec![declaration("lookup")]),
        namespace("third", vec![declaration("lookup")]),
    ];
    let mut state = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        std::iter::once(original).chain(additions.clone()).collect(),
    )
    .unwrap();
    let (snapshot, updates) = state.render_diff(PreviousSectionState::Known(&previous));
    let (prefix, remaining) = super::super::split_prefix_updates(updates);
    assert_eq!(
        prefix,
        vec![
            ContextualUserFragment::into(IncrementalToolsUpdate(
                ResolvedIncrementalToolMessages::default().tool_update_hint
            )),
            item(additions.clone()),
        ]
    );
    assert!(remaining.is_empty());
    state.messages.tool_update_hint.clear();
    let (_, updates) = state.render_diff(PreviousSectionState::Known(&previous));
    let (prefix, remaining) = super::super::split_prefix_updates(updates);
    assert_eq!(prefix, vec![item(additions)]);
    assert!(remaining.is_empty());
    assert!(
        state
            .render_diff(PreviousSectionState::Known(&snapshot.unwrap()))
            .1
            .is_empty()
    );
}

#[test_case::test_case(
    None,
    "Updated namespace guidance.",
    "Updated instructions for the functions namespace:\nUpdated namespace guidance."
)]
#[test_case::test_case(
    Some(("Catalog {name}: ", "Cleared {name}.")),
    "Literal {name} and {instructions}.",
    "Catalog functions: Literal {name} and {instructions}."
)]
#[test_case::test_case(
    Some(("", "Cleared {name}.")),
    "Runtime instructions.",
    "Runtime instructions."
)]
#[test_case::test_case(
    Some(("Catalog {name}: ", "Cleared {name}.")),
    "",
    "Cleared functions."
)]
#[test_case::test_case(Some(("Catalog {name}: ", "")), "", "")]
fn namespace_description_change_does_not_repeat_unchanged_tools(
    wording: Option<(&str, &str)>,
    instructions: &str,
    expected: &str,
) {
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace("functions", vec![declaration("lookup")])],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let mut updated = namespace("functions", vec![declaration("lookup")]);
    updated["description"] = json!(instructions);
    let mut messages = ResolvedIncrementalToolMessages::default();
    if let Some((prefix, cleared_template)) = wording {
        messages.namespace_instructions_prefix = prefix.to_string();
        messages.namespace_instructions_cleared = cleared_template.to_string();
    }
    let current = TopLevelToolsState::new(messages, vec![updated]).unwrap();
    let (snapshot, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(
        merge_world_state_updates(updates),
        if expected.is_empty() {
            Vec::new()
        } else {
            vec![ContextualUserFragment::into(
                DeveloperInstructions::new(expected).with_metadata(
                    codex_protocol::models::ContentItemMetadata::tool(Some(
                        codex_protocol::models::ContentItemNamespace::Functions,
                    )),
                ),
            )]
        }
    );
    assert!(
        current
            .render_diff(PreviousSectionState::Known(&snapshot.unwrap()))
            .1
            .is_empty()
    );
}

#[test]
fn tool_type_change_keeps_the_callable_name_available() {
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace(
            "functions",
            vec![declaration("lookup"), declaration("removed")],
        )],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let custom = json!({"type": "custom", "name": "lookup", "description": "Look up a value.",
        "format": {"type": "text"}});
    let updated = namespace("functions", vec![custom]);
    let current =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![updated.clone()]).unwrap();
    let (_, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(
        merge_world_state_updates(updates),
        vec![
            ContextualUserFragment::into(IncrementalToolsUpdate(
                ResolvedIncrementalToolMessages::default().tool_update_hint
            )),
            item(vec![updated]),
            ContextualUserFragment::into(RemovedTools {
                messages: Default::default(),
                tools: vec!["functions.removed".to_string()],
                ..Default::default()
            }),
        ]
    );
}

#[test]
fn namespace_removals_emit_one_notice() {
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![
            namespace(
                "functions",
                vec![
                    declaration("lookup"),
                    declaration("removed"),
                    declaration("also_removed"),
                ],
            ),
            namespace("function", vec![declaration("lookup")]),
            namespace("other", vec![declaration("lookup")]),
            json!({"type": "web_search"}),
        ],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let current = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace("functions", vec![declaration("lookup")])],
    )
    .unwrap();
    let (_, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(
        merge_world_state_updates(updates),
        vec![ContextualUserFragment::into(RemovedTools {
            messages: Default::default(),
            namespaces: vec!["function".to_string(), "other".to_string()],
            tools: vec![
                "functions.also_removed".to_string(),
                "functions.removed".to_string(),
                "web_search".to_string(),
            ],
            ..Default::default()
        })]
    );
}

#[test]
fn namespace_replaced_by_builtin_keeps_the_replacement_available() {
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![namespace("web_search", vec![declaration("lookup")])],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let replacement = json!({"type": "web_search"});
    let current = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![replacement.clone()],
    )
    .unwrap();
    let (_, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    assert_eq!(
        merge_world_state_updates(updates),
        vec![
            item(vec![replacement]),
            ContextualUserFragment::into(RemovedTools {
                messages: Default::default(),
                tools: vec!["web_search.lookup".to_string()],
                ..Default::default()
            }),
        ],
    );
}

#[test]
fn hidden_exec_is_not_reintroduced_and_returning_exec_restores_full_catalog() {
    let original = exec_declaration("Shared MCP Types:", "grammar");
    let exec_definitions = Arc::new(vec![ExecDefinition {
        key: "Tool: tools.a".to_string(),
        description: "### a\ndeclare const tools: { a(): Promise<string> };".to_string(),
    }]);
    let current =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![original.clone()])
            .unwrap()
            .with_incremental_exec_tools(Some(Arc::clone(&exec_definitions)));
    let (baseline, full) = current.render_diff(PreviousSectionState::Absent);
    assert_eq!(
        merge_world_state_updates(full),
        vec![ResponseItem::AdditionalTools {
            id: None,
            role: "developer".to_string(),
            tools: Arc::from(vec![original.clone()])
        },]
    );
    let hidden = TopLevelToolsState::new(/*messages*/ Default::default(), Vec::new())
        .unwrap()
        .with_incremental_exec_tools(Some(exec_definitions));
    let (empty, updates) = hidden.render_diff(PreviousSectionState::Known(&baseline.unwrap()));
    assert_eq!(
        merge_world_state_updates(updates),
        vec![ContextualUserFragment::into(RemovedTools {
            namespaces: vec!["functions".to_string()],
            ..Default::default()
        })],
    );
    // Retain identities for removals on return, but require a fresh exec declaration.
    let restored: TopLevelToolsSnapshot =
        serde_json::from_value(serde_json::to_value(empty.unwrap()).unwrap()).unwrap();
    let namespace_instructions = ContextualUserFragment::into(
        DeveloperInstructions::new(
            "The functions namespace no longer has additional instructions.".to_string(),
        )
        .with_metadata(ContentItemMetadata::tool(Some(
            "functions".to_string().into(),
        ))),
    );
    assert_eq!(
        merge_world_state_updates(
            current
                .render_diff(PreviousSectionState::Known(&restored))
                .1
        ),
        vec![
            namespace_instructions.clone(),
            ResponseItem::AdditionalTools {
                id: None,
                role: "developer".to_string(),
                tools: Arc::from(vec![original.clone()])
            }
        ],
    );

    // A full restore also withdraws definitions removed while exec was hidden.
    let without_entries =
        TopLevelToolsState::new(/*messages*/ Default::default(), vec![original.clone()])
            .unwrap()
            .with_incremental_exec_tools(Some(Arc::new(Vec::new())));
    assert_eq!(
        merge_world_state_updates(
            without_entries
                .render_diff(PreviousSectionState::Known(&restored))
                .1
        ),
        vec![
            namespace_instructions,
            ResponseItem::AdditionalTools {
                id: None,
                role: "developer".to_string(),
                tools: Arc::from(vec![original]),
            },
            ContextualUserFragment::into(RemovedExecDefinitions {
                header: ResolvedIncrementalToolMessages::default()
                    .exec_tools_removed_definitions_header,
                names: vec!["Tool: tools.a".to_string()],
            }),
        ],
    );
}

#[test_case::test_case(json!({}), None, None; "bundled")]
#[test_case::test_case(json!({"exec_tools_update_hint": null, "exec_tools_removed_definitions_header": null}), None, None; "null_fields")]
#[test_case::test_case(json!({"exec_tools_update_hint": "é".repeat(257), "exec_tools_removed_definitions_header": "Catalog removals:"}), None, Some("Catalog removals:".to_string()); "oversized_update_preserves_removal")]
#[test_case::test_case(json!({"exec_tools_update_hint": "Catalog update.", "exec_tools_removed_definitions_header": "é".repeat(257)}), Some("Catalog update.".to_string()), None; "oversized_removal_preserves_update")]
#[test_case::test_case(json!({"exec_tools_update_hint": "é".repeat(256), "exec_tools_removed_definitions_header": "🐈".repeat(128)}), Some("é".repeat(256)), Some("🐈".repeat(128)); "utf8_byte_limit")]
fn changed_and_added_entries_share_one_update_and_removed_entries_are_withdrawn(
    overrides: Value,
    expected_update_hint: Option<String>,
    expected_removal_header: Option<String>,
) {
    let definition = exec_declaration("Shared MCP Types:", "grammar");
    let original = TopLevelToolsState::new(
        /*messages*/ Default::default(),
        vec![definition.clone()],
    )
    .unwrap()
    .with_incremental_exec_tools(Some(Arc::new(vec![
        ExecDefinition {
            key: "Tool: tools.a".to_string(),
            description: "### a\ndeclare const tools: { a(): Promise<string> };".to_string(),
        },
        ExecDefinition {
            key: "Tool: tools.b".to_string(),
            description: "### b\ndeclare const tools: { b(): Promise<string> };".to_string(),
        },
    ])));
    let baseline = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();

    let mut model = model_info_from_slug("test-model");
    model.model_messages =
        Some(serde_json::from_value(json!({"tools": {"incremental_tools": overrides}})).unwrap());
    let current = TopLevelToolsState::new(
        ResolvedModelMessages::from_model(&model).incremental_tools(),
        vec![definition],
    )
    .unwrap()
    .with_incremental_exec_tools(Some(Arc::new(vec![
        ExecDefinition {
            key: "Tool: tools.a".to_string(),
            description:
                "### a\nChanged a.\ndeclare const tools: { a(value: number): Promise<number> };"
                    .to_string(),
        },
        ExecDefinition {
            key: "Tool: tools.c".to_string(),
            description: "### c\ndeclare const tools: { c(): Promise<boolean> };".to_string(),
        },
    ])));
    let (snapshot, updates) = current.render_diff(PreviousSectionState::Known(&baseline));
    let defaults = ResolvedIncrementalToolMessages::default();
    let expected_update_hint = expected_update_hint.unwrap_or(defaults.exec_tools_update_hint);
    let expected_removal_header =
        expected_removal_header.unwrap_or(defaults.exec_tools_removed_definitions_header);
    assert_eq!(
        merge_world_state_updates(updates),
        vec![
            ContextualUserFragment::into(IncrementalToolsUpdate(format!(
                "{expected_update_hint}\n\n## Namespace: functions\n### a\nChanged a.\ndeclare const tools: {{ a(value: number): Promise<number> }};\n\n### c\ndeclare const tools: {{ c(): Promise<boolean> }};",
            ))),
            ContextualUserFragment::into(RemovedExecDefinitions {
                header: expected_removal_header,
                names: vec!["Tool: tools.b".to_string()],
            }),
        ]
    );
    assert!(
        current
            .render_diff(PreviousSectionState::Known(&snapshot.unwrap()))
            .1
            .is_empty()
    );
}

#[test_case::test_case("Find in ALL_TOOLS:", true; "both_discovery_routes")]
#[test_case::test_case("", true; "suppressed_exec_section")]
#[test_case::test_case("", false; "no_discovery_route")]
fn deferred_members_do_not_withdraw_discoverable_namespaces(exec_header: &str, discoverable: bool) {
    use crate::tools::handlers::DynamicToolHandler;
    use crate::tools::registry::ToolRegistry;
    use codex_protocol::dynamic_tools::DynamicToolFunctionSpec;
    use codex_protocol::dynamic_tools::DynamicToolNamespaceSpec;

    let original = TopLevelToolsState::new(
        Default::default(),
        vec![
            namespace("builds", vec![declaration("status"), declaration("cancel")]),
            namespace("tickets", vec![declaration("show")]),
            namespace("jobs", vec![declaration("stop")]),
        ],
    )
    .unwrap();
    let snapshot = original
        .render_diff(PreviousSectionState::Absent)
        .0
        .unwrap();
    let mut registry = ToolRegistry::default();
    for (ns, member) in [
        ("builds", "status"),
        ("tickets", "show"),
        ("jobs", "status"),
    ] {
        registry.add(DynamicToolHandler::new_in_namespace(
            &DynamicToolNamespaceSpec {
                name: ns.into(),
                description: "Operations.".into(),
                tools: Vec::new(),
            },
            &DynamicToolFunctionSpec {
                name: member.into(),
                description: "Operation.".into(),
                input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
                defer_loading: true,
            },
        ).expect("dynamic tool"));
    }
    let specs = if discoverable {
        vec![ToolSpec::ToolSearch {
            execution: "client".into(),
            description: "Search.".into(),
            parameters: Default::default(),
        }]
    } else {
        Vec::new()
    };
    let router = ToolRouter::from_parts(
        registry,
        specs,
        BTreeMap::from([
            (
                "builds__status".into(),
                ToolName::namespaced("builds", "status"),
            ),
            (
                "jobs__status".into(),
                ToolName::namespaced("jobs", "status"),
            ),
            // Only a different winner can be called under this identifier.
            ("tickets__show".into(), ToolName::plain("tickets__show")),
        ]),
        None,
        None,
        &[],
    );
    let mut model = model_info_from_slug("test-model");
    model.model_messages = Some(
        serde_json::from_value(json!({"tools": {"incremental_tools": {
            "deferred_tools_exec_header": exec_header,
            "deferred_tools_search_header": "Search:",
            "removed_tools_header":"Gone:",
            "removed_namespaces_header":"Gone namespaces:",
        }}}))
        .unwrap(),
    );
    let current = TopLevelToolsState::new(
        ResolvedModelMessages::from_model(&model).incremental_tools(),
        Vec::new(),
    )
    .unwrap()
    .with_tool_router(Arc::new(router), discoverable);
    let (after, updates) = current.render_diff(PreviousSectionState::Known(&snapshot));
    let rendered = merge_world_state_updates(updates);
    let [ResponseItem::Message { content, role, .. }] = rendered.as_slice() else {
        panic!("expected one update: {rendered:?}");
    };
    assert_eq!(role, "developer");
    let expected = if !discoverable {
        "Gone namespaces:\n- builds\n- jobs\n- tickets"
    } else if exec_header.is_empty() {
        "Gone:\n- builds.cancel\n- jobs.stop\n\nSearch:\n- tickets.show"
    } else {
        "Gone:\n- builds.cancel\n- jobs.stop\n\nFind in ALL_TOOLS:\n- builds.status → builds__status\n\nSearch:\n- tickets.show"
    };
    assert_eq!(content, &vec![input_text(expected)]);
    let after = after.unwrap();
    assert!(
        current
            .render_diff(PreviousSectionState::Known(&after))
            .1
            .is_empty()
    );
    let (_, restored) = original.render_diff(PreviousSectionState::Known(&after));
    assert_eq!(
        merge_world_state_updates(restored)
            .iter()
            .filter(|item| matches!(item, ResponseItem::AdditionalTools { .. }))
            .count(),
        1
    );
}
