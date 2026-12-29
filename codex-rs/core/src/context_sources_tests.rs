use super::*;
use crate::session::TurnInput;
use crate::session::UserInputMetadata;
use codex_protocol::models::ResponseItem;
use codex_thread_store::PersistContext;
use codex_user_input::ResolvedUserInput;
use pretty_assertions::assert_eq;

async fn record(session: &Arc<Session>, step: &Arc<StepContext>, text: &str) {
    let input = TurnInput::UserInput {
        content: vec![ResolvedUserInput::Text {
            text: text.to_string(),
            text_elements: Vec::new(),
        }],
        client_id: None,
        metadata: UserInputMetadata::default(),
    };
    assert!(
        !crate::session::turn::run_hooks_and_record_input_entries(
            session,
            &step.turn,
            &step.settings.model_info,
            Some(&[input]),
            &[],
            PersistContext::Standard,
        )
        .await
        .unwrap()
    );
}

fn outputs(history: &crate::context_manager::ContextManager) -> Vec<String> {
    history
        .raw_items()
        .filter_map(|item| match item {
            ResponseItem::FunctionCallOutput {
                name: Some(name),
                output,
                ..
            } if name == "attachments" => Some(serde_json::to_string(&output.body).unwrap()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn accepted_input_reads_at_recording_and_retains_original_sources() {
    let (directory, session, step) = tests::fixture().await;
    let path = directory.path().join("file");
    std::fs::write(&path, "QUEUED_BYTES").unwrap();
    let input = "Read @file @missing";
    std::fs::write(&path, "RECORDED_BYTES").unwrap();
    record(&session, &step, input).await;
    let first = outputs(&session.clone_history().await);
    assert_eq!(first.len(), 1);
    assert!(first[0].contains("RECORDED_BYTES"));
    assert!(first[0].contains("CONTENT NOT ATTACHED"));
    assert!(!first[0].contains("QUEUED_BYTES"));
    std::fs::write(&path, "NEW_EXPLICIT_BYTES").unwrap();
    record(&session, &step, "Continue without another source reference").await;
    assert_eq!(outputs(&session.clone_history().await), first);
    record(&session, &step, "Read @file again").await;
    let later = outputs(&session.clone_history().await);
    assert_eq!(later.len(), 2);
    assert_eq!(later[0], first[0]);
    assert!(later[1].contains("NEW_EXPLICIT_BYTES"));
}

#[tokio::test]
async fn directories_keep_ignored_depth_bounded_name_trees() {
    let (directory, session, step) = tests::fixture().await;
    let root = directory.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "ignored\n").unwrap();
    std::fs::write(root.join("ignored"), "IGNORED_BODY").unwrap();
    std::fs::create_dir_all(root.join("nested/deeper")).unwrap();
    std::fs::write(root.join("nested/.gitignore"), "excluded\n").unwrap();
    std::fs::write(root.join("nested/excluded"), "EXCLUDED_BODY").unwrap();
    std::fs::write(root.join("nested/child"), "NO_FILE_BODIES").unwrap();
    std::fs::write(root.join("nested/deeper/too_deep"), "DEEP_BODY").unwrap();
    std::fs::write(root.join("@literal"), "LITERAL_BODY").unwrap();
    record(&session, &step, "Read @.").await;
    let result = outputs(&session.clone_history().await).join("");
    assert!(result.contains("- nested/"));
    assert!(result.contains("- child"));
    assert!(result.contains("- deeper/"));
    assert!(result.contains("- @literal"));
    for absent in [
        "- ignored",
        "- excluded",
        "- .git/",
        "too_deep",
        "NO_FILE_BODIES",
        "LITERAL_BODY",
        "CONTENT NOT ATTACHED",
    ] {
        assert!(!result.contains(absent), "{result}");
    }
    for i in 0..300 {
        std::fs::write(root.join(format!("entry{i:03}")), "").unwrap();
    }
    record(&session, &step, "Read @.").await;
    let result = outputs(&session.clone_history().await).pop().unwrap();
    assert!(result.contains("TRUNCATED"));
    assert!(result.len() < 20_000);
}

#[test]
fn message_blocks_are_literal_for_user_and_agent_sources() {
    let text = r#"π `$inline` ``a ` $embedded `` \`$after_escape \$escaped
~~~json
["$quoted", "@file", "mchanges:blue1"]
~~~
'$plain/references/test.md#L3'."#;
    let direct = [
        "$inline",
        "$embedded",
        "$after_escape",
        "$plain/references/test.md#L3",
    ];
    let log = "```\nplugin @tailwindcss/vite:generate:build $demo mchanges:blue1\n```";
    assert!(!has_message_sources(log));
    assert!(user_references([log], true).is_empty());
    assert!(completion_sources(log).is_empty());
    assert_eq!(references(text), direct);
    assert_eq!(
        user_references([text], /*select_linked_skills*/ true),
        direct
    );
    assert_eq!(
        scan_references(
            text,
            ReferenceScan::Nested(ReferenceFormat::Markdown, &HashSet::new())
        ),
        [
            "$after_escape",
            "@file",
            "mchanges:blue1",
            "$plain/references/test.md#L3"
        ]
    );
}

#[tokio::test]
async fn reload_ignores_incidental_variables_but_keeps_selected_skill_failures() {
    let (directory, session, step) = tests::fixture().await;
    let variables = r#"script: echo "$old" $props.id $derived $7== $old"#;
    std::fs::write(
        directory.path().join("notes.txt"),
        format!("{variables}\n@handoff.md"),
    )
    .unwrap();
    std::fs::write(
        directory.path().join("handoff.md"),
        format!("{variables}\n$missing-skill $missing-skill"),
    )
    .unwrap();
    let mut outcomes = Vec::new();
    acquire_selection(
        &session,
        &step,
        &ReloadSelection {
            sources: vec!["@notes.txt".into(), "$explicit".into()],
        },
        &CancellationToken::new(),
        Some(&mut outcomes),
    )
    .await
    .unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|s| (s.reference.as_str(), s.success))
            .collect::<Vec<_>>(),
        [
            ("@notes.txt", true),
            ("$explicit", false),
            ("@handoff.md", true),
            ("$missing-skill", false)
        ]
    );
}

#[tokio::test]
async fn nested_skill_examples_do_not_produce_acquisition_results() {
    let (directory, session, step) = tests::fixture().await;
    let guide = r#"`... $example ...`

    $indented

```sh
"$quoted"
@child.txt
```
$missing"#;
    std::fs::write(directory.path().join("guide.MD"), guide).unwrap();
    std::fs::write(
        directory.path().join("child.txt"),
        "@leaf.md @state.JsOn#L3",
    )
    .unwrap();
    std::fs::write(directory.path().join("leaf.md"), "`$too_deep`").unwrap();
    std::fs::write(
        directory.path().join("state.JsOn"),
        "{\n    \"skills\": [\n        \"$deep\"\n    ]\n}",
    )
    .unwrap();
    let mut outcomes = Vec::new();
    let acquired = acquire_selection(
        &session,
        &step,
        &ReloadSelection {
            sources: vec!["@guide.MD".to_owned()],
        },
        &CancellationToken::new(),
        Some(&mut outcomes),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(acquired.contains(guide));
    assert_eq!(
        outcomes
            .iter()
            .map(|source| (source.reference.as_str(), source.success))
            .collect::<Vec<_>>(),
        [
            ("@guide.MD", true),
            ("@child.txt", true),
            ("$missing", false),
            ("@leaf.md", true),
            ("@state.JsOn#L3", true),
            ("$deep", false),
        ]
    );
}

#[test]
fn explicit_skill_sources_replace_only_the_matching_stock_prompt() {
    assert_eq!(
        message_skill_sources([r"Use $review and $review/references/a.md, not \$ignored"])
            .collect::<Vec<_>>(),
        ["review", "review/references/a.md"]
    );
}

#[test]
fn linked_skill_selection_does_not_acquire_the_label_as_a_source() {
    let user_references =
        |text: &str| super::user_references([text], /*select_linked_skills*/ true);
    for link in [
        "[$deploy](skill://executor-04/deploy/SKILL.md)",
        "[$deploy] (/workspace/skills/deploy/SKILL.md)",
    ] {
        assert!(user_references(link).is_empty());
        for parts in [["$deploy", link], [link, "$deploy"]] {
            assert!(message_skill_sources(parts).next().is_none());
        }
        assert_eq!(
            super::user_references([link], /*select_linked_skills*/ false),
            ["$deploy"]
        );
        for prompt in [format!("$deploy {link}"), format!("{link} $deploy")] {
            assert!(message_skill_sources([prompt.as_str()]).next().is_none());
        }
        assert_eq!(
            user_references(&format!("{link} $deploy/guide.md $review @notes.md")),
            ["$deploy/guide.md", "$review", "@notes.md"]
        );
    }
    assert_eq!(
        user_references("Use $deploy and $deploy/guide.md"),
        ["$deploy", "$deploy/guide.md"]
    );
    assert_eq!(user_references("[$deploy](not-a-skill)"), ["$deploy"]);
}
