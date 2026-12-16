use super::*;
use pretty_assertions::assert_eq;

#[test]
fn update_spends_budget_only_on_accepted_rows_and_their_new_roots() {
    let mut draft = UpdateDraft {
        last_plugin: None,
        message: CatalogMessage::Update {
            heading: "\n## Cloud skills update\n".to_string(),
        },
        skill_lines: Vec::new(),
        root_lines: Vec::new(),
    };
    let skill = |line: &str, alias: &str, root: &str| CatalogSkill {
        plugin: None,
        snapshot: SkillEntrySnapshot {
            fingerprint: String::new(),
            shown: false,
            grant: None,
        },
        line: line.to_string(),
        host_path_line: None,
        root: Some(AliasRoot {
            name: alias.to_string(),
            value: root.into(),
        }),
    };
    let notes = skill(
        "- release-notes: (cloud package: c0/notes)",
        "c0",
        "skill://writing",
    );
    let docs = skill("- docs: (cloud package: c0/docs)", "c0", "skill://writing");
    let expected = "\n## Cloud skills update\n### Skill roots\nThese mappings replace earlier mappings for the same aliases.\n- `c0` = `skill://writing`\n### Added or updated skills:\n- release-notes: (cloud package: c0/notes)\n- docs: (cloud package: c0/docs)\n";
    let mut remaining = SkillMetadataBudget::Characters(expected.chars().count());
    let mut snapshot = CatalogSnapshot::default();
    let large = skill(&"a".repeat(remaining.limit()), "c1", "skill://design");

    assert!(!draft.try_append_skill(
        &large,
        &mut snapshot,
        &mut remaining,
        /*restored_path*/ None
    ));
    assert!(draft.try_append_skill(
        &notes,
        &mut snapshot,
        &mut remaining,
        /*restored_path*/ None
    ));
    assert!(draft.try_append_skill(
        &docs,
        &mut snapshot,
        &mut remaining,
        /*restored_path*/ None
    ));

    assert_eq!(draft.into_body("Cloud").as_deref(), Some(expected));
    assert_eq!(
        snapshot.roots,
        BTreeMap::from([("c0".into(), "skill://writing".into())])
    );
    assert_eq!(snapshot.usage.characters, expected.chars().count());
    assert_eq!(remaining, SkillMetadataBudget::Characters(0));
}

fn host_delta(names: &[&str], pathless: bool) -> CatalogDelta {
    plugin_delta(names, pathless, codex_config::SkillCatalogLayout::Legacy)
}

fn plugin_delta(
    names: &[&str],
    pathless: bool,
    layout: codex_config::SkillCatalogLayout,
) -> CatalogDelta {
    use crate::catalog::SkillAuthority;
    use crate::catalog::SkillCatalog;
    use crate::catalog::SkillCatalogEntry;
    use crate::catalog::SkillPackageId;
    use crate::catalog::SkillResourceId;
    use crate::catalog::SkillSourceKind;
    use crate::render::PreparedSkillCatalog;
    use crate::render::SkillCatalogRenderPolicy;

    let catalog = SkillCatalog {
        entries: names
            .iter()
            .map(|&name| {
                let path = format!("/workspace/skills/{name}/SKILL.md");
                SkillCatalogEntry::new(
                    SkillPackageId(path.clone()),
                    SkillAuthority::new(SkillSourceKind::Host, "host"),
                    name,
                    "Instructions",
                    SkillResourceId::new(path),
                )
                .with_plugin_id(Some("tools@market".into()))
            })
            .collect(),
        ..SkillCatalog::default()
    };
    let policy = SkillCatalogRenderPolicy::CORE_COMPATIBLE
        .with_layout(layout)
        .with_omitted_descriptions(/*omit_descriptions*/ true)
        .with_pathless_host_skills(pathless);
    let prepared = PreparedSkillCatalog::new(&catalog, policy);
    let mut rendered = prepared
        .render(
            SkillMetadataBudget::Characters(8_000),
            /*include_skills_usage_instructions*/ false,
        )
        .expect("skill catalog");
    rendered.entries = prepared.entries_for_render(
        &rendered, /*grants*/ None, /*primary_environment*/ None,
    );
    CatalogDelta {
        rendered: Some(rendered),
        include_usage: false,
        tracks_grants: true,
        allocation: None,
    }
}

#[test]
fn pathless_updates_announce_names_and_restore_already_shown_paths_at_zero_budget() {
    let initial = build_initial_catalog("Host", host_delta(&["notes"], /*pathless*/ false));
    let mut remaining = SkillMetadataBudget::Characters(8_000);
    let named = build_catalog_update(
        "Host",
        &host_delta(&["notes"], /*pathless*/ true),
        initial.snapshot,
        &mut remaining,
    );
    let body = named.body.expect("mode update");
    assert!(body.contains(HOST_READ_INSTRUCTIONS));
    assert!(body.contains("\n- notes\n"));
    assert!(!body.contains("/workspace/"));
    let delta = host_delta(&["notes", "docs"], /*pathless*/ false);
    let mut remaining = SkillMetadataBudget::Characters(0);
    let restored = build_catalog_update("Host", &delta, named.snapshot, &mut remaining);
    let body = restored.body.expect("restored path");
    assert!(body.contains("- notes: (file: /workspace/skills/notes/SKILL.md)"));
    assert!(!body.contains("- docs"));
    assert_eq!(remaining, SkillMetadataBudget::Characters(0));
    let unchanged = build_catalog_update("Host", &delta, restored.snapshot, &mut remaining);
    assert_eq!(unchanged.body, None);
}

#[test]
fn grouped_catalog_resumes_once_restores_grants_and_resets_to_fresh_inventory() {
    let grouped = |names: &[&str], pathless| {
        plugin_delta(
            names,
            pathless,
            codex_config::SkillCatalogLayout::Descriptions,
        )
    };
    let initial = build_initial_catalog("Host", grouped(&["notes"], true));
    let saved = serde_json::to_value(&initial.snapshot).expect("serialize snapshot");
    let mut remaining = SkillMetadataBudget::Characters(8000);
    let resumed = build_catalog_update(
        "Host",
        &grouped(&["notes", "docs", "mail"], true),
        serde_json::from_value(saved).expect("resume snapshot"),
        &mut remaining,
    );
    let body = resumed.body.expect("new children only");
    assert_eq!(body.matches("- Plugin tools@market").count(), 1);
    assert!(body.contains("- docs"));
    assert!(body.contains("- mail"));
    assert!(!body.contains("- notes"));
    let mut remaining = SkillMetadataBudget::Characters(0);
    let mut paths = build_catalog_update(
        "Host",
        &grouped(&["notes", "docs", "mail"], false),
        resumed.snapshot,
        &mut remaining,
    );
    let restored = paths.body.expect("read route correction");
    assert!(restored.contains("- notes: (file: /workspace/skills/notes/SKILL.md)"));
    for snapshot in paths.snapshot.entries.values_mut() {
        snapshot.grant = Some(GrantStatus::Active);
    }
    let withdrawn = build_catalog_update(
        "Host",
        &grouped(&["notes"], false),
        paths.snapshot,
        &mut remaining,
    );
    assert!(
        withdrawn
            .body
            .expect("withdrawal")
            .contains(REVALIDATE_SKILLS)
    );
    let restored = build_catalog_update(
        "Host",
        &grouped(&["notes", "docs"], false),
        withdrawn.snapshot,
        &mut remaining,
    );
    assert!(
        restored
            .body
            .expect("restoration")
            .contains(RESTORED_SKILLS)
    );
    let fresh = build_initial_catalog("Host", grouped(&["notes", "docs"], false));
    let body = fresh.body.expect("full listing");
    assert_eq!(body.matches("- Plugin tools@market").count(), 1);
    assert!(body.contains("/notes/SKILL.md"));
    assert!(body.contains("/docs/SKILL.md"));
    assert!(!body.contains("/mail/SKILL.md"));
}
