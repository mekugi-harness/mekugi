//! Diffs the one-level Responses Lite catalog: namespaces of callable tools and built-ins.
//! Missing state starts a fresh catalog; this section does not migrate legacy history.
//! One developer notice precedes each incremental namespace batch; catalog hashes are unchanged.
//! Deferred members stay discoverable and must not be advertised as removed.
use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateHash;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::ContextualUserFragment;
use crate::context::DeveloperInstructions;
use crate::tools::router::ToolRouter;
use codex_code_mode::ExecDefinition;
use codex_code_mode::PUBLIC_TOOL_NAME;
use codex_extension_api::ExtensionData;
use codex_prompts::ResolvedIncrementalToolMessages;
use codex_protocol::DEFAULT_FUNCTION_NAMESPACE;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::Result;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ContentItemMetadata;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::input_text;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

/// A single turn-local entry. Only the ordered specs determine serialization and hashes.
/// Routes and granular exec updates still come from each captured step.
struct ToolDeclarations {
    specs: Arc<[ToolSpec]>,
    definitions: Vec<Value>,
    hashes: BTreeMap<String, WorldStateHash>,
}

/// The exact serialized Responses Lite declarations visible in one captured step.
pub(crate) struct TopLevelToolsState {
    messages: ResolvedIncrementalToolMessages,
    declarations: Arc<ToolDeclarations>,
    tool_router: Option<Arc<ToolRouter>>,
    code_mode_available: bool,
    /// Whether this captured step uses granular exec catalog updates.
    incremental_exec_tools: bool,
    /// Diffable entries for the current CodeModeOnly catalog; absent in other tool modes.
    exec_definitions: Option<Arc<Vec<ExecDefinition>>>,
}

/// Ordinary catalogs keep their landed flat format; exec mode adds its own comparison state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum TopLevelToolsSnapshot {
    WithExec {
        tools: BTreeMap<String, WorldStateHash>,
        /// Stable entry keys and definition hashes, retained while exec is unavailable.
        exec: BTreeMap<String, WorldStateHash>,
    },
    ToolsOnly(BTreeMap<String, WorldStateHash>),
}

impl ToolDeclarations {
    fn for_specs(specs: Arc<[ToolSpec]>, turn_data: &ExtensionData) -> Result<Arc<Self>> {
        if let Some(cached) = turn_data.get::<Self>()
            && (Arc::ptr_eq(&cached.specs, &specs) || cached.specs == specs)
        {
            return Ok(cached);
        }

        // Serialize and check collisions outside the attachment lock. A failed build
        // leaves the last valid entry intact.
        let definitions = codex_tools::create_tools_json_for_responses_lite(
            specs
                .iter()
                .filter(|tool| !matches!(tool, ToolSpec::WebSearch { .. })),
        )?;
        let declarations = Arc::new(Self::new(specs, definitions)?);
        turn_data.insert_arc(Arc::clone(&declarations));
        Ok(declarations)
    }

    #[expect(
        clippy::expect_used,
        reason = "the Responses Lite serializer emits objects"
    )]
    fn new(specs: Arc<[ToolSpec]>, definitions: Vec<Value>) -> Result<Self> {
        let mut hashes = BTreeMap::new();
        let mut insert_hash = |name: String, definition: &Value| -> Result<()> {
            let hash = WorldStateHash::from_json(definition);
            if hashes.insert(name.clone(), hash).is_some() {
                return Err(CodexErrorDetails::ToolCollision(name).into());
            }
            Ok(())
        };
        for definition in &definitions {
            let name = definition_name(definition);
            let Some(members) = definition["tools"].as_array() else {
                insert_hash(name.to_string(), definition)?;
                continue;
            };
            for tool in members {
                insert_hash(format!("{name}.{}", definition_name(tool)), tool)?;
            }
            // Hash the namespace separately without cloning all of its members.
            let header = definition
                .as_object()
                .expect("serialized namespace")
                .iter()
                .filter(|(key, _)| *key != "tools")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<Value>();
            insert_hash(name.to_string(), &header)?;
        }
        Ok(Self {
            specs,
            definitions,
            hashes,
        })
    }
}

impl TopLevelToolsState {
    pub(crate) fn for_router(
        messages: ResolvedIncrementalToolMessages,
        router: Arc<ToolRouter>,
        code_mode_available: bool,
        turn_data: &ExtensionData,
    ) -> Result<Self> {
        let declarations = ToolDeclarations::for_specs(router.model_visible_specs(), turn_data)?;
        let exec_definitions = router.exec_definitions();
        Ok(Self {
            messages,
            declarations,
            tool_router: Some(router),
            code_mode_available,
            incremental_exec_tools: exec_definitions.is_some(),
            exec_definitions,
        })
    }
}

// Input comes from create_tools_json_for_responses_lite: namespaces and their members have
// names; built-ins are identified by type. Namespace members cannot contain namespaces.
#[expect(
    clippy::expect_used,
    reason = "the Responses Lite serializer gives every declaration a name or type"
)]
fn definition_name(definition: &Value) -> &str {
    definition["name"]
        .as_str()
        .unwrap_or_else(|| definition["type"].as_str().expect("serialized tool type"))
}

impl WorldStateSection for TopLevelToolsState {
    const ID: &'static str = "top_level_tools";
    type Snapshot = TopLevelToolsSnapshot;

    fn render_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        let (previous, previous_exec) = match previous {
            PreviousSectionState::Known(TopLevelToolsSnapshot::WithExec { tools, exec }) => {
                (Some(tools), Some(exec))
            }
            PreviousSectionState::Known(TopLevelToolsSnapshot::ToolsOnly(tools)) => {
                (Some(tools), None)
            }
            PreviousSectionState::Absent | PreviousSectionState::Unknown => (None, None),
        };
        // Only an advertised CodeModeOnly exec declaration gets granular updates.
        let exec_catalog = self.exec_definitions.as_ref().and_then(|entries| {
            self.declarations.definitions.iter().find_map(|namespace| {
                if namespace["type"] != "namespace"
                    || namespace["name"] != DEFAULT_FUNCTION_NAMESPACE
                {
                    return None;
                }
                let exec = namespace["tools"]
                    .as_array()?
                    .iter()
                    .find(|tool| tool["type"] == "custom" && tool["name"] == PUBLIC_TOOL_NAME)?;
                Some((namespace, exec, entries.as_slice()))
            })
        });
        let manages_exec = exec_catalog.is_some();
        let mut updates = self.render_declaration_updates(previous, manages_exec);
        self.append_removed_tools(previous, &mut updates);
        let snapshot = if self.incremental_exec_tools {
            let exec =
                self.append_exec_updates(previous, previous_exec, exec_catalog, &mut updates);
            TopLevelToolsSnapshot::WithExec {
                tools: self.declarations.hashes.clone(),
                exec,
            }
        } else {
            TopLevelToolsSnapshot::ToolsOnly(self.declarations.hashes.clone())
        };
        // Persist empty catalogs as known comparison baselines.
        (Some(snapshot), updates)
    }
}

impl TopLevelToolsState {
    /// Render added or changed declarations and namespace instruction updates.
    fn render_declaration_updates(
        &self,
        previous: Option<&BTreeMap<String, WorldStateHash>>,
        manages_exec: bool,
    ) -> Vec<WorldStateUpdate> {
        let changed = |name: &str| {
            previous.and_then(|previous| previous.get(name)) != self.declarations.hashes.get(name)
        };
        let mut namespace_updates = Vec::new();
        let mut tools = Vec::new();
        // Tool declarations: collect changed standalone tools and namespace members.
        for definition in &self.declarations.definitions {
            let name = definition_name(definition);
            let Some(members) = definition["tools"].as_array() else {
                if changed(name) {
                    tools.push(definition.clone());
                }
                continue;
            };
            let mut changed_members = Vec::new();
            for tool in members {
                let tool_name = format!("{name}.{}", definition_name(tool));
                if manages_exec && previous.is_some() && tool_name == "functions.exec" {
                    continue;
                }
                if changed(&tool_name) {
                    changed_members.push(tool.clone());
                }
            }
            if !changed_members.is_empty() {
                let mut namespace = definition.clone();
                namespace["tools"] = Value::Array(changed_members);
                tools.push(namespace);
            } else if changed(name) && (previous.is_some() || !manages_exec) {
                // Namespace instruction updates use text because declarations require a member.
                let instructions = definition["description"].as_str().unwrap_or_default();
                let text = if instructions.is_empty() {
                    self.messages
                        .namespace_instructions_cleared
                        .replace("{name}", name)
                } else {
                    let mut text = self
                        .messages
                        .namespace_instructions_prefix
                        .replace("{name}", name);
                    text.push_str(instructions);
                    text
                };
                if !text.is_empty() {
                    namespace_updates.push(WorldStateUpdate::fragment(
                        DeveloperInstructions::new(text).with_metadata(ContentItemMetadata::tool(
                            Some(name.to_string().into()),
                        )),
                    ));
                }
            }
        }
        let mut updates = Vec::new();
        if !tools.is_empty() {
            // Incremental tool updates: introduce an appended batch of namespace declarations.
            if previous.is_some()
                && tools.iter().any(|tool| tool["type"] == "namespace")
                && !self.messages.tool_update_hint.is_empty()
            {
                updates.push(WorldStateUpdate::prefix_item(ContextualUserFragment::into(
                    IncrementalToolsUpdate(self.messages.tool_update_hint.clone()),
                )));
            }
            updates.push(WorldStateUpdate::prefix_item(
                ResponseItem::AdditionalTools {
                    id: None,
                    role: "developer".to_string(),
                    tools: Arc::from(tools),
                },
            ));
        }
        updates.extend(namespace_updates);
        updates
    }

    /// Group removals only when the namespace has no remaining discovery route.
    fn append_removed_tools(
        &self,
        previous: Option<&BTreeMap<String, WorldStateHash>>,
        updates: &mut Vec<WorldStateUpdate>,
    ) {
        if let Some(previous) = previous {
            // Removal notices: withdraw namespaces and tools absent from the current catalog.
            // Namespace and member names cannot contain dots. A qualified key identifies
            // its old namespace without changing the persisted header/member hash format.
            let mut namespaces = previous
                .keys()
                .filter_map(|key| key.split_once('.').map(|(namespace, _)| namespace))
                .filter(|namespace| {
                    previous.contains_key(*namespace)
                        && !self.declarations.hashes.contains_key(*namespace)
                })
                .collect::<BTreeSet<_>>();
            let mut tools = previous
                .keys()
                .filter(|key| !self.declarations.hashes.contains_key(*key))
                .filter(|key| !namespaces.contains(key.as_str()))
                .cloned()
                .collect::<Vec<_>>();
            let deferred = self.separate_deferred_tools(&mut tools, &mut namespaces);
            tools.retain(|key| {
                !key.split_once('.')
                    .is_some_and(|(ns, _)| namespaces.contains(ns))
            });
            if !namespaces.is_empty() || !tools.is_empty() || !deferred.is_empty() {
                updates.push(
                    WorldStateUpdate::fragment(RemovedTools {
                        messages: self.messages.clone(),
                        namespaces: namespaces.into_iter().map(str::to_string).collect(),
                        tools,
                        deferred,
                    })
                    .standalone(),
                );
            }
        }
    }

    fn separate_deferred_tools(
        &self,
        tools: &mut Vec<String>,
        namespaces: &mut BTreeSet<&str>,
    ) -> BTreeMap<DeferredRoute, Vec<String>> {
        let mut deferred = BTreeMap::<_, Vec<_>>::new();
        if !tools.is_empty()
            && let Some(router) = &self.tool_router
        {
            let has_tool_search = router
                .model_visible_specs()
                .iter()
                .any(|spec| matches!(spec, ToolSpec::ToolSearch { .. }));
            let deferred_route = |name: &ToolName| {
                let tool = router
                    .registered_tool(name)
                    .filter(|tool| tool.exposure.is_deferred())?;
                let nested = codex_code_mode::normalize_code_mode_identifier(
                    &codex_tools::code_mode_name_for_tool_name(name),
                );
                // Check the exact exec binding because different tools can share a JS name.
                let route = if self.code_mode_available
                    && router
                        .code_mode_tool_names()
                        .get(&nested)
                        .is_some_and(|winner| winner.clone().with_default_namespace() == *name)
                {
                    DeferredRoute::Exec
                } else if has_tool_search
                    && (tool.runtime.immutable_spec().is_some()
                        || tool.runtime.search_info().is_some())
                {
                    DeferredRoute::ToolSearch
                } else {
                    return None;
                };
                Some((route, nested))
            };
            tools.retain(|qualified| {
                let Some((namespace, member)) = qualified.split_once('.') else {
                    return true;
                };
                let Some((route, nested)) =
                    deferred_route(&ToolName::namespaced(namespace, member))
                else {
                    return true;
                };
                if !route.header(&self.messages).is_empty() {
                    let label = match route {
                        DeferredRoute::Exec => format!("{qualified} → {nested}"),
                        DeferredRoute::ToolSearch => qualified.clone(),
                    };
                    deferred.entry(route).or_default().push(label);
                }
                // Keep the namespace off the removal list even when we suppress the notice.
                namespaces.remove(namespace);
                false
            });
            // Check deferred siblings that never appeared in the prior direct snapshot.
            if !namespaces.is_empty() {
                for tool in router.deferred_tools() {
                    let name = tool.runtime.tool_name().with_default_namespace();
                    if let Some(namespace) = name.namespace.as_deref()
                        && namespaces.contains(namespace)
                        && deferred_route(&name).is_some()
                    {
                        namespaces.remove(namespace);
                        if namespaces.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        deferred
    }

    /// Append exec catalog updates and return the matching comparison snapshot.
    fn append_exec_updates(
        &self,
        previous: Option<&BTreeMap<String, WorldStateHash>>,
        previous_exec: Option<&BTreeMap<String, WorldStateHash>>,
        exec_catalog: Option<(&Value, &Value, &[ExecDefinition])>,
        updates: &mut Vec<WorldStateUpdate>,
    ) -> BTreeMap<String, WorldStateHash> {
        // Retain entry hashes while functions.exec is not advertised.
        // When it returns, send the full current catalog and withdraw removed entries.
        let mut exec = BTreeMap::new();
        if let Some((namespace, declaration, entries)) = exec_catalog {
            exec = entries
                .iter()
                .map(|entry| {
                    (
                        entry.key.clone(),
                        WorldStateHash::from_json(&Value::String(entry.description.clone())),
                    )
                })
                .collect();
            if previous_exec.is_some()
                && previous.is_some_and(|tools| tools.contains_key("functions.exec"))
            {
                // Incremental tool updates: append entries; the exec declaration stays frozen.
                let changed = entries
                    .iter()
                    .filter(|entry| {
                        previous_exec.and_then(|previous| previous.get(&entry.key))
                            != exec.get(&entry.key)
                    })
                    .collect::<Vec<_>>();
                if !changed.is_empty() {
                    let update =
                        render_exec_update(&changed, &self.messages.exec_tools_update_hint);
                    updates.push(WorldStateUpdate::fragment(update).standalone());
                }
            } else if let Some(previous_tools) = previous {
                // When granular updates start, reuse the full declaration if it is already current.
                if previous_exec.is_none()
                    && previous_tools.get("functions.exec")
                        == self.declarations.hashes.get("functions.exec")
                {
                    return exec;
                }
                let mut namespace = namespace.clone();
                namespace["tools"] = Value::Array(vec![declaration.clone()]);
                updates.push(WorldStateUpdate::prefix_item(
                    ResponseItem::AdditionalTools {
                        id: None,
                        role: "developer".to_string(),
                        tools: Arc::from(vec![namespace]),
                    },
                ));
            }
            // Removal notices: include exec entries removed while it was unavailable.
            if let Some(previous) = previous_exec {
                let removed = previous
                    .keys()
                    .filter(|key| !exec.contains_key(*key))
                    .cloned()
                    .collect::<Vec<_>>();
                if !removed.is_empty() {
                    updates.push(
                        WorldStateUpdate::fragment(RemovedExecDefinitions {
                            header: self.messages.exec_tools_removed_definitions_header.clone(),
                            names: removed,
                        })
                        .standalone(),
                    );
                }
            }
        } else if let Some(previous) = previous_exec {
            exec = previous.clone();
        }
        exec
    }
}

/// An appended catalog hint or exec definition update, retained or discarded with its baseline.
pub(crate) struct IncrementalToolsUpdate(pub(crate) String);

impl IncrementalToolsUpdate {
    pub(crate) const KIND: &str = "tools.incremental_update";
}

impl ContextualUserFragment for IncrementalToolsUpdate {
    fn role(&self) -> &'static str {
        "developer"
    }

    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind(Self::KIND.to_string())
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("", "")
    }

    fn body(&self) -> ContentItem {
        input_text(self.0.clone())
    }
}

/// Keep the order of the lists independent of their model-catalog wording.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum DeferredRoute {
    Exec,
    ToolSearch,
}

impl DeferredRoute {
    fn header(self, messages: &ResolvedIncrementalToolMessages) -> &str {
        match self {
            Self::Exec => messages.deferred_tools_exec_header.as_str(),
            Self::ToolSearch => messages.deferred_tools_search_header.as_str(),
        }
    }
}

#[derive(Default)]
struct RemovedTools {
    messages: ResolvedIncrementalToolMessages,
    namespaces: Vec<String>,
    tools: Vec<String>,
    deferred: BTreeMap<DeferredRoute, Vec<String>>,
}

impl ContextualUserFragment for RemovedTools {
    fn role(&self) -> &'static str {
        "developer"
    }

    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("tools.removed_definition".to_string())
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("", "")
    }

    /// Distinguish changes to discovery from removals in one notice.
    fn body(&self) -> ContentItem {
        let sections = [
            (
                self.messages.removed_namespaces_header.as_str(),
                &self.namespaces,
            ),
            (self.messages.removed_tools_header.as_str(), &self.tools),
        ]
        .into_iter()
        .chain(
            self.deferred
                .iter()
                .map(|(route, names)| (route.header(&self.messages), names)),
        );
        let mut body = String::new();
        for (header, names) in sections {
            if names.is_empty() {
                continue;
            }
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(header);
            for name in names {
                body.push_str("\n- ");
                body.push_str(name);
            }
        }
        input_text(body)
    }
}

/// Render a nonempty batch of complete replacement definitions with the exec update hint.
fn render_exec_update(definitions: &[&ExecDefinition], hint: &str) -> IncrementalToolsUpdate {
    let description = definitions
        .iter()
        .map(|entry| entry.description.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut text = hint.to_owned();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str("## Namespace: functions\n");
    text.push_str(&description);
    IncrementalToolsUpdate(text)
}

/// Removal notice containing the stable keys of withdrawn tools or namespace instructions.
struct RemovedExecDefinitions {
    /// Guidance preceding the removed keys; an empty header emits only the keys.
    header: String,
    /// Stable entry keys that are no longer present in the current catalog.
    names: Vec<String>,
}

impl ContextualUserFragment for RemovedExecDefinitions {
    fn role(&self) -> &'static str {
        "developer"
    }

    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("tools.removed_definition".to_string())
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("", "")
    }

    fn body(&self) -> ContentItem {
        let mut text = self.header.clone();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str("- ");
        text.push_str(&self.names.join("\n- "));
        input_text(text)
    }
}

#[cfg(test)]
#[path = "top_level_tools_tests.rs"]
mod tests;
