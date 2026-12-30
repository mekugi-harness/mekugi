use super::*;
use pretty_assertions::assert_eq;

#[test]
fn managed_changes_keep_full_state_and_require_a_visible_base() {
    let initial = format!("\n{}old\n", "unchanged\n".repeat(200));
    let current = initial.replace("old", "new");
    let section = managed_skills_section(Some(initial.clone()), None);
    let (before, _) = section.render_diff(PreviousWorldStateSection::Absent);
    let next = managed_skills_section(Some(current.clone()), before.as_ref());
    let (snapshot, update) =
        next.render_diff(PreviousWorldStateSection::Known(before.as_ref().unwrap()));
    let snapshot = snapshot.unwrap();
    assert_eq!(snapshot["body"], current);
    let text = update.unwrap().body().clone().into_text().unwrap();
    assert!(text.contains("-old\n+new"));
    assert!(text.len() < current.len() / 4);
    let again = managed_skills_section(Some(current.clone()), Some(&snapshot));
    let base = format!("{SKILLS_INSTRUCTIONS_OPEN_TAG}{initial}{SKILLS_INSTRUCTIONS_CLOSE_TAG}");
    assert!(again.matches_retained_fragment("developer", &base));
    assert!(!again.matches_retained_fragment("user", &base));
    assert_eq!(
        again
            .render_diff(PreviousWorldStateSection::Known(&snapshot))
            .1,
        None
    );
    for missing in [
        PreviousWorldStateSection::Absent,
        PreviousWorldStateSection::Unknown,
    ] {
        assert_eq!(
            again.render_diff(missing).1.unwrap().body(),
            &input_text(current.clone())
        );
    }
    let removed = managed_skills_section(None, Some(&snapshot));
    assert_eq!(
        removed
            .render_diff(PreviousWorldStateSection::Known(&snapshot))
            .1
            .unwrap()
            .body(),
        &input_text(NO_HOST_SKILLS_BODY.to_string())
    );
}

#[test]
fn managed_revealed_skill_emits_diff_inside_skills_frame() {
    let format_catalog = |xml: &str| {
        format!(
            "\n## Host skills (replaces any previous host catalog)\n{xml}Use `skills-mgr get NAME` to read a skill, or `skills-mgr get NAME/FILE` for a reference. Expand grouped reference paths first. Append `start:end` for an inclusive, 1-based line range.\nUse `skills-mgr run NAME/SCRIPT [args...]` to run a skill script.\n"
        )
    };
    let initial = format_catalog(
        "<skills>\n  <skill name=\"common\">unique-common description</skill>\n</skills>\n",
    );
    let revealed = format_catalog(
        "<skills>\n  <skill name=\"common\">unique-common description</skill>\n  <skill name=\"conditional\">unique-conditional description</skill>\n</skills>\n",
    );
    let (before, first_fragment) = managed_skills_section(Some(initial.clone()), None)
        .render_diff(PreviousWorldStateSection::Absent);
    let first_fragment = first_fragment.unwrap();
    assert_eq!(
        first_fragment.markers(),
        (SKILLS_INSTRUCTIONS_OPEN_TAG, SKILLS_INSTRUCTIONS_CLOSE_TAG)
    );
    let (after, update_fragment) = managed_skills_section(Some(revealed), before.as_ref())
        .render_diff(PreviousWorldStateSection::Known(before.as_ref().unwrap()));
    let update_fragment = update_fragment.unwrap();
    assert_eq!(
        update_fragment.markers(),
        (SKILLS_INSTRUCTIONS_OPEN_TAG, SKILLS_INSTRUCTIONS_CLOSE_TAG)
    );
    let update_text = update_fragment.body().clone().into_text().unwrap();
    assert!(update_text.contains("## Host skills update"));
    assert!(
        update_text
            .contains("+  <skill name=\"conditional\">unique-conditional description</skill>")
    );
    assert!(!update_text.contains("## Host skills (replaces"));
    let base = format!("{SKILLS_INSTRUCTIONS_OPEN_TAG}{initial}{SKILLS_INSTRUCTIONS_CLOSE_TAG}");
    let check = managed_skills_section(Some(initial), after.as_ref());
    assert!(check.matches_retained_fragment("developer", &base));
}

#[cfg(unix)]
#[tokio::test]
async fn untrusted_and_missing_trust_never_execute_managed_skill_commands() {
    use crate::ManagedSkills;
    use crate::ManagedSkillsAuthority;
    use crate::ManagedSkillsTrust;
    use codex_exec_server::LOCAL_ENVIRONMENT_ID;
    use codex_extension_api::ExtensionData;
    use codex_protocol::protocol::EnvironmentConfigState;
    use codex_protocol::protocol::TurnEnvironmentSelection;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use codex_utils_path_uri::PathUri;

    let tmp = tempfile::tempdir().unwrap();
    let skill_dir = tmp.path().join(".agents/skills/cmd-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: cmd-skill\ndescription: cmd gated skill\n---\ncmd body\n",
    )
    .unwrap();
    let marker = tmp.path().join("command-ran");
    std::fs::write(
        tmp.path().join(".skills-mgr.json"),
        serde_json::json!({
            "schema_revision": 3,
            "skills": {
                "cmd-skill": {"enabled": "true && touch command-ran"}
            }
        })
        .to_string(),
    )
    .unwrap();
    let cwd = AbsolutePathBuf::from_absolute_path(tmp.path()).unwrap();
    let env = TurnEnvironmentSelection {
        environment_id: LOCAL_ENVIRONMENT_ID.to_owned(),
        cwd: PathUri::from_abs_path(&cwd),
        workspace_roots: Vec::new(),
        config: EnvironmentConfigState::FromThread,
        selected_capability_roots: Default::default(),
    };

    for authority in [
        None,
        Some(ManagedSkillsAuthority::Disabled),
        Some(ManagedSkillsAuthority::InventoryOnly),
    ] {
        let turn = ExtensionData::new("turn");
        if let Some(authority) = authority {
            turn.insert(ManagedSkillsTrust::new(move |_| {
                Box::pin(async move { authority })
            }));
        }
        let managed = ManagedSkills::for_turn(&turn, &env).unwrap();
        if authority != Some(ManagedSkillsAuthority::InventoryOnly) {
            assert_eq!(managed.catalog(false).await.unwrap(), None);
        }
        let _ = managed.catalog(true).await;
        let _ = managed.is_enabled().await;
        let _ = managed.get("cmd-skill").await;
        let _ = managed.resolves_selection("cmd-skill").await;
        assert!(
            !marker.exists(),
            "command predicate executed unexpectedly for authority={authority:?}"
        );
    }

    let trusted_turn = ExtensionData::new("turn");
    trusted_turn.insert(ManagedSkillsTrust::new(|_| {
        Box::pin(async { ManagedSkillsAuthority::Trusted })
    }));
    let trusted = ManagedSkills::for_turn(&trusted_turn, &env).unwrap();
    let catalog = trusted.catalog(false).await.unwrap().unwrap();
    assert!(catalog.contains("cmd gated skill"));
    assert!(marker.exists());
}
