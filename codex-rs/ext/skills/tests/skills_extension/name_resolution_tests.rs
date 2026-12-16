//! Display names resolve through the same policy-checked routes as package locators.

use super::*;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn skill_names_preserve_package_and_alias_precedence_in_both_versions() -> TestResult {
    for discovery_v2 in [false, true] {
        let cloud = cloud_skill("work").with_alias_root("skill://Plugin_123");
        let mut hidden = cloud_skill("hidden").hidden_from_prompt();
        hidden.name = cloud.name.clone();
        let mut disabled = cloud_skill("disabled").disabled();
        disabled.name = cloud.name.clone();
        let disabled_package = disabled.id.0.clone();
        let mut entries = vec![cloud.clone(), hidden, disabled];
        for (id, name) in [
            ("package-shadow", cloud.id.0.as_str()),
            ("alias-shadow", "c0/work"),
            ("disabled-package-shadow", disabled_package.as_str()),
            ("disabled-alias-shadow", "c0/disabled"),
        ] {
            let mut shadow = cloud_skill(id);
            shadow.name = name.to_string();
            entries.push(shadow);
        }
        let mut harness =
            MergeHarness::new(provider(vec![]), provider(entries), default_config()).await?;
        if !discovery_v2 {
            harness.snapshots = None;
        }
        harness.turn_store.insert(selected_plugins(&[None], &[]));
        let tools = harness.tools(&harness.step_store).await;
        for tool in if discovery_v2 {
            vec!["read", "installations"]
        } else {
            vec!["read"]
        } {
            let expected = call_tool(&tools, tool, json!({"package": cloud.id.0})).await?;
            for package in [cloud.name.as_str(), "c0/work"] {
                assert_eq!(
                    call_tool(&tools, tool, json!({"package": package})).await?,
                    expected,
                    "{tool}: {package} (discovery_v2={discovery_v2})",
                );
            }
            if tool == "read" {
                assert_eq!(expected["resource"], cloud.main_prompt.as_str());
            }
            for package in [disabled_package.as_str(), "c0/disabled"] {
                assert_eq!(
                    call_tool(&tools, tool, json!({"package": package})).await,
                    Err(FunctionCallError::RespondToModel(
                        "skill package is not available".to_string()
                    )),
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn listed_skill_names_preserve_merged_locations_and_source_filters() -> TestResult {
    let mut cloud = cloud_skill("work");
    let mut executor = installed_skill("first", "work")?;
    // A valid qualified name can exceed the byte limit in skills.list.
    cloud.name = format!("x:{}", "🦀".repeat(64));
    executor.name.clone_from(&cloud.name);
    let harness = MergeHarness::new(
        provider(vec![executor]),
        provider(vec![cloud.clone()]),
        default_config(),
    )
    .await?;
    harness
        .turn_store
        .insert(selected_plugins(&[None, Some("env-1:first")], &[]));
    let tools = harness.tools(&harness.step_store).await;
    let listed = call_tool(&tools, "list", json!({"authority": {"kind": "cloud"}})).await?;
    for tool in ["read", "installations"] {
        for source in [
            Value::Null,
            json!({"kind": "cloud"}),
            json!({"kind": "executor", "environment_id": "env-1"}),
        ] {
            assert_eq!(
                call_tool(
                    &tools,
                    tool,
                    json!({"package": listed["skills"][0]["name"], "source": source})
                )
                .await?,
                call_tool(
                    &tools,
                    tool,
                    json!({"package": cloud.id.0, "source": source})
                )
                .await?,
                "{tool}: {source}",
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn ambiguous_skill_names_require_a_package_locator() -> TestResult {
    let prefix = format!("x:{}", "🦀".repeat(63));
    let mut first = cloud_skill("work");
    first.name = format!("{prefix}🦀");
    let mut second = cloud_skill("another");
    second.name = first.name.clone();
    let mut shorter = cloud_skill("shorter");
    shorter.name = prefix.clone();
    let hidden = cloud_skill("hidden").hidden_from_prompt();
    let disabled = cloud_skill("disabled").disabled();
    let harness = MergeHarness::new(
        provider(vec![]),
        provider(vec![first.clone(), second, shorter, hidden, disabled]),
        default_config(),
    )
    .await?;
    harness.turn_store.insert(selected_plugins(&[None], &[]));
    let tools = harness.tools(&harness.step_store).await;
    for tool in ["read", "installations"] {
        for name in [&first.name, &prefix] {
            assert_eq!(
                call_tool(&tools, tool, json!({"package": name})).await,
                Err(FunctionCallError::RespondToModel(
                    "skill name is ambiguous; use skills.list and pass the package for the intended skill".to_string(),
                )),
            );
        }
        for package in ["deploy:hidden", "deploy:disabled"] {
            assert_eq!(
                call_tool(&tools, tool, json!({"package": package})).await,
                Err(FunctionCallError::RespondToModel(
                    "skill package is not available".to_string()
                )),
            );
        }
        call_tool(&tools, tool, json!({"package": first.id.0})).await?;
    }
    Ok(())
}

#[tokio::test]
async fn list_filters_visible_plugin_skills_before_pagination() -> TestResult {
    let mut standalone =
        cloud_skill("standalone").with_remote_plugin_id(/*remote_plugin_id*/ None);
    standalone.name = "notion:standalone".into();
    let mut unrelated = cloud_skill("unrelated").with_remote_plugin_id(Some("Plugin_other".into()));
    unrelated.name = "other:unrelated".into();
    let mut hidden = cloud_skill("hidden")
        .with_remote_plugin_id(Some("Plugin_other".into()))
        .hidden_from_prompt();
    hidden.name = "notion:hidden".into();
    let mut disabled = cloud_skill("disabled").disabled();
    disabled.name = "notion:disabled".into();
    let mut denied = cloud_skill("denied").with_remote_plugin_id(Some("Plugin_denied".into()));
    denied.name = "notion:denied".into();
    let mut entries = vec![standalone, unrelated, hidden, disabled, denied];
    entries.extend((0..21).map(|i| {
        let mut skill = cloud_skill(&format!("work-{i:02}"));
        skill.name = format!("notion:work-{i:02}");
        skill
    }));

    let mut executor =
        installed_skill("local", "executor")?.with_remote_plugin_id(/*remote_plugin_id*/ None);
    executor.name = "notion:executor".into();
    let harness = MergeHarness::new(
        provider(vec![executor]),
        provider(entries),
        default_config(),
    )
    .await?;
    let mut selection = selected_plugins(&[None], &["Plugin_denied"]);
    selection.plugins.extend(
        ["Plugin_other", "Plugin_denied"].map(|id| SelectedPluginIdentity {
            selected_root_id: None,
            plugin_id: PluginIdentity::Remote {
                remote_plugin_id: id.into(),
            },
        }),
    );
    selection.plugins.push(SelectedPluginIdentity {
        selected_root_id: Some("env-1:local".into()),
        plugin_id: PluginIdentity::Local {
            plugin_id: "local".into(),
        },
    });
    harness.turn_store.insert(selection);
    let tools = harness.tools(&harness.step_store).await;

    let unfiltered = call_tool(&tools, "list", json!({"authority": {"kind": "cloud"}})).await?;
    let unfiltered_skills = unfiltered["skills"].as_array().unwrap();
    assert_eq!(unfiltered_skills.len(), 20);
    assert_eq!(unfiltered_skills[0]["name"], "notion:standalone");
    assert_eq!(unfiltered_skills[1]["name"], "other:unrelated");

    let mut args = json!({"authority": {"kind": "cloud"}, "plugin": "notion"});
    let first = call_tool(&tools, "list", args.clone()).await?;
    args["cursor"] = first["next_cursor"].clone();
    assert!(args["cursor"].is_string());
    let second = call_tool(&tools, "list", args).await?;
    assert_eq!(first["skills"].as_array().unwrap().len(), 20);
    assert_eq!(second["next_cursor"], Value::Null);
    let names = first["skills"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["skills"].as_array().unwrap())
        .map(|skill| skill["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        (0..21)
            .map(|i| format!("notion:work-{i:02}"))
            .collect::<Vec<_>>()
    );
    assert!(
        call_tool(
            &tools,
            "list",
            json!({"authority": {"kind": "cloud"}, "cursor": first["next_cursor"]}),
        )
        .await
        .is_err()
    );
    let executor = call_tool(
        &tools,
        "list",
        json!({"authority": {"kind": "executor"}, "plugin": "notion"}),
    )
    .await?;
    assert_eq!(executor["skills"].as_array().unwrap().len(), 1);
    assert_eq!(executor["skills"][0]["name"], "notion:executor");
    Ok(())
}

#[tokio::test]
async fn list_handles_ambiguous_and_unknown_plugin_names() -> TestResult {
    let first = cloud_skill("first");
    let second = cloud_skill("second").with_remote_plugin_id(Some("Plugin_456".into()));
    let mut sibling = cloud_skill("sibling");
    sibling.name = "other:sibling".into();
    let harness = MergeHarness::new(
        provider(vec![]),
        provider(vec![first, second, sibling]),
        default_config(),
    )
    .await?;
    let mut selection = selected_plugins(&[None], &[]);
    selection.plugins.push(SelectedPluginIdentity {
        selected_root_id: None,
        plugin_id: PluginIdentity::Remote {
            remote_plugin_id: "Plugin_456".into(),
        },
    });
    harness.turn_store.insert(selection);
    let tools = harness.tools(&harness.step_store).await;
    assert_eq!(
        call_tool(
            &tools,
            "list",
            json!({"authority": {"kind": "cloud"}, "plugin": "deploy"}),
        )
        .await,
        Err(FunctionCallError::RespondToModel(
            "skills.list plugin name is ambiguous".to_string()
        ))
    );
    let unique = call_tool(
        &tools,
        "list",
        json!({"authority": {"kind": "cloud"}, "plugin": "other"}),
    )
    .await?;
    assert_eq!(
        unique["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| skill["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["deploy:first", "other:sibling"]
    );
    assert_eq!(
        call_tool(
            &tools,
            "list",
            json!({"authority": {"kind": "cloud"}, "plugin": "unknown"}),
        )
        .await?,
        json!({"skills": [], "warnings": [], "next_cursor": null})
    );
    Ok(())
}
