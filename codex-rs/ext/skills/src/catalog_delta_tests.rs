use super::*;
use pretty_assertions::assert_eq;

#[test]
fn update_spends_budget_only_on_accepted_rows_and_their_new_roots() {
    let mut draft = UpdateDraft {
        message: CatalogMessage::Update {
            heading: "\n## Cloud skills update\n".to_string(),
        },
        skill_lines: Vec::new(),
        root_lines: Vec::new(),
    };
    let skill = |line: &str, alias: &str, root: &str| CatalogSkill {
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
            })
            .collect(),
        ..SkillCatalog::default()
    };
    let policy = SkillCatalogRenderPolicy::CORE_COMPATIBLE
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
