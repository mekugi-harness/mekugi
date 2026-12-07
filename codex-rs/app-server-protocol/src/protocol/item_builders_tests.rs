use super::*;
use crate::protocol::thread_history::build_turns_from_rollout_items;
use crate::protocol::v2::ThreadItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::GuardianAssessmentStatus;
use codex_protocol::protocol::TurnStartedEvent;
use codex_rollout::RolloutItem;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn read_command_actions_preserve_native_and_foreign_paths() {
    let api_key = "sk-abcdefghijklmnopqrstuvwxyz123456";
    for (cwd_uri, relative_path, expected_path) in [
        (
            "file:///home/alice/repo",
            "src/main.rs",
            "/home/alice/repo/src/main.rs",
        ),
        (
            "file:///C:/Users/Alice%20Smith/repo",
            r"src\main.rs",
            r"C:\Users\Alice Smith\repo\src\main.rs",
        ),
        (
            "file:///C:/Users/Alice%20Smith/repo",
            r"C:src\main.rs",
            r"C:\Users\Alice Smith\repo\src\main.rs",
        ),
        (
            "file://server/share/repo",
            r"src\main.rs",
            r"\\server\share\repo\src\main.rs",
        ),
    ] {
        let cwd = PathUri::parse(cwd_uri).expect("valid cross-platform cwd");
        let command = format!("cat {relative_path}");
        let parsed_cmd = vec![
            ParsedCommand::Read {
                cmd: command.clone(),
                name: "main.rs".to_string(),
                path: PathBuf::from(relative_path),
            },
            ParsedCommand::ListFiles {
                cmd: "ls".to_string(),
                path: Some("subdir".to_string()),
            },
            ParsedCommand::Search {
                cmd: format!("rg {api_key}"),
                query: Some(api_key.to_string()),
                path: Some("src".to_string()),
            },
            ParsedCommand::Search {
                cmd: "rg needle".to_string(),
                query: Some("needle".to_string()),
                path: Some("src".to_string()),
            },
        ];

        assert_eq!(
            serde_json::to_value(command_actions_for_path_uri(&parsed_cmd, &cwd))
                .expect("command actions should serialize"),
            json!([
                {
                    "type": "read",
                    "command": command,
                    "name": "main.rs",
                    "path": expected_path,
                },
                {
                    "type": "listFiles",
                    "command": "ls",
                    "path": "subdir",
                },
                {
                    "type": "search",
                    "command": "rg [REDACTED_SECRET]",
                    "query": "[REDACTED_SECRET]",
                    "path": "src",
                },
                {
                    "type": "search",
                    "command": "rg needle",
                    "query": "needle",
                    "path": "src",
                },
            ]),
            "resolving command actions against {cwd_uri}",
        );
    }
}

#[test]
fn guardian_stdin_reviews_preserve_parent_command_history() {
    let cwd = PathUri::parse("file:///home/alice/repo").expect("valid cwd URI");
    let begin = ExecCommandBeginEvent {
        call_id: "terminal-command".into(),
        plugin_id: None,
        script_path: None,
        process_id: Some("42".into()),
        turn_id: "turn-1".into(),
        started_at_ms: 1_000,
        command: vec!["cat".into()],
        cwd: cwd.clone(),
        parsed_cmd: vec![ParsedCommand::Unknown { cmd: "cat".into() }],
        source: ExecCommandSource::UnifiedExecStartup,
        interaction_input: None,
    };
    let start_turn = |turn_id: &str| {
        RolloutItem::EventMsg(EventMsg::TurnStarted(TurnStartedEvent {
            turn_attribution: None,
            turn_id: turn_id.into(),
            root_turn_id: None,
            trace_id: None,
            started_at: None,
            model_context_window: None,
            collaboration_mode_kind: Default::default(),
        }))
    };
    let mut items = vec![
        start_turn("turn-1"),
        RolloutItem::EventMsg(EventMsg::ExecCommandBegin(begin.clone())),
        start_turn("turn-2"),
    ];
    let expected = build_turns_from_rollout_items(&items);
    assert_eq!(expected.len(), 2);
    assert_eq!(
        expected[0].items,
        [ThreadItem {
            payload: build_command_execution_begin_item(&begin),
            started_at_ms: Some(begin.started_at_ms),
            completed_at_ms: None,
            approval: None,
        }],
    );
    assert!(expected[1].items.is_empty());

    let assessment = GuardianAssessmentEvent {
        review_reason: None,
        model_context: None,
        id: "review-stdin".into(),
        target_item_id: Some("terminal-command".into()),
        plugin_id: None,
        script_path: None,
        turn_id: "turn-2".into(),
        started_at_ms: 2_000,
        completed_at_ms: None,
        status: GuardianAssessmentStatus::InProgress,
        risk_level: None,
        user_authorization: None,
        rationale: None,
        decision_source: None,
        action: GuardianAssessmentAction::WriteStdin {
            approval_id: "stdin-approval".into(),
            process_id: "42".into(),
            stdin: "yes\n".into(),
            cwd,
        },
    };

    for turn_id in ["turn-1", "turn-2"] {
        for status in [
            GuardianAssessmentStatus::InProgress,
            GuardianAssessmentStatus::Approved,
            GuardianAssessmentStatus::Denied,
            GuardianAssessmentStatus::TimedOut,
            GuardianAssessmentStatus::Aborted,
        ] {
            items.push(RolloutItem::EventMsg(EventMsg::GuardianAssessment(
                GuardianAssessmentEvent {
                    review_reason: None,
                    turn_id: turn_id.into(),
                    status,
                    ..assessment.clone()
                },
            )));
            assert_eq!(
                build_turns_from_rollout_items(&items),
                expected,
                "stdin review {status:?} in {turn_id} must preserve command history",
            );
            items.pop();
        }
    }
}

#[test]
fn fs_read_file_command_execution_projects_reads_live_and_on_replay() {
    let cwd = PathUri::parse("file:///workspace").expect("cwd");
    let item = codex_protocol::items::CommandExecutionItem {
        sandbox_type: None,
        model_context: None,
        id: "code-mode-read:1".into(),
        plugin_id: None,
        script_path: None,
        process_id: None,
        command: vec![
            "fs.readFile".into(),
            "README.md".into(),
            "src/lib.rs".into(),
        ],
        cwd,
        parsed_cmd: vec![
            ParsedCommand::Read {
                cmd: "fs.readFile README.md".into(),
                name: "README.md".into(),
                path: PathBuf::from("README.md"),
            },
            ParsedCommand::Read {
                cmd: "fs.readFile src/lib.rs".into(),
                name: "lib.rs".into(),
                path: PathBuf::from("src/lib.rs"),
            },
        ],
        source: ExecCommandSource::Agent,
        interaction_input: None,
        status: codex_protocol::items::CommandExecutionStatus::Completed,
        aggregated_output: None,
        exit_code: Some(0),
        duration: None,
    };

    let live = crate::protocol::v2::ThreadItemPayload::from(
        codex_protocol::items::TurnItem::CommandExecution(item.clone()),
    );
    let crate::protocol::v2::ThreadItemPayload::CommandExecution {
        command,
        display,
        command_actions,
        aggregated_output,
        exit_code,
        ..
    } = &live
    else {
        panic!("expected CommandExecution payload");
    };
    assert_eq!(command, "fs.readFile README.md src/lib.rs");
    assert_eq!(*aggregated_output, None);
    assert_eq!(*exit_code, Some(0));
    assert_eq!(
        *display,
        Some(crate::protocol::v2::CommandDisplay {
            script: "fs.readFile README.md src/lib.rs".into(),
            segments: Vec::new(),
            step_kinds: vec![crate::protocol::v2::CommandStepKind::Read],
            step_subjects: vec![Some("README.md src/lib.rs".into())],
            step_details: vec![Some(crate::protocol::v2::CommandStepDetail::Reads {
                targets: vec![
                    crate::protocol::v2::CommandReadTarget {
                        path: "README.md".into(),
                        ranges: Vec::new(),
                    },
                    crate::protocol::v2::CommandReadTarget {
                        path: "src/lib.rs".into(),
                        ranges: Vec::new(),
                    },
                ],
            })],
            effective_cwd: None,
            omit_from_transcript: false,
        })
    );
    assert_eq!(command_actions.len(), 2);

    let rollout = vec![
        RolloutItem::EventMsg(EventMsg::TurnStarted(TurnStartedEvent {
            turn_attribution: None,
            turn_id: "turn-1".into(),
            root_turn_id: None,
            trace_id: None,
            started_at: None,
            model_context_window: None,
            collaboration_mode_kind: Default::default(),
        })),
        RolloutItem::EventMsg(EventMsg::ItemCompleted(
            codex_protocol::protocol::ItemCompletedEvent {
                thread_id: codex_protocol::ThreadId::default(),
                turn_id: "turn-1".into(),
                item: codex_protocol::items::TurnItem::CommandExecution(item),
                content_token_count: None,
                started_at_ms: Some(1_000),
                completed_at_ms: 1_050,
            },
        )),
    ];
    let replayed = build_turns_from_rollout_items(&rollout);
    assert_eq!(replayed.len(), 1);
    assert_eq!(replayed[0].items.len(), 1);
    assert_eq!(replayed[0].items[0].payload, live);
    assert_eq!(replayed[0].items[0].started_at_ms, Some(1_000));
    assert_eq!(replayed[0].items[0].completed_at_ms, Some(1_050));
}
