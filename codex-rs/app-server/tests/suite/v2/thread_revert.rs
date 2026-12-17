use anyhow::Result;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use app_test_support::create_final_assistant_message_sse_response;
use app_test_support::create_mock_responses_server_repeating_assistant;
use codex_app_server_protocol::AskForApproval;
use codex_app_server_protocol::ClientInfo;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::CommandExecutionSource;
use codex_app_server_protocol::InitializeCapabilities;
use codex_app_server_protocol::ItemCompletedNotification;
use codex_app_server_protocol::JSONRPCError;
use codex_app_server_protocol::JSONRPCMessage;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::SortDirection;
use codex_app_server_protocol::ThreadAwayModeAction;
use codex_app_server_protocol::ThreadAwayModeParams;
use codex_app_server_protocol::ThreadAwayModeResponse;
use codex_app_server_protocol::ThreadForkParams;
use codex_app_server_protocol::ThreadForkResponse;
use codex_app_server_protocol::ThreadHistoryMode;
use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::ThreadItemsListCursor;
use codex_app_server_protocol::ThreadItemsListParams;
use codex_app_server_protocol::ThreadItemsListResponse;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadRevertParams;
use codex_app_server_protocol::ThreadRevertPreviewParams;
use codex_app_server_protocol::ThreadRevertPreviewResponse;
use codex_app_server_protocol::ThreadRevertResponse;
use codex_app_server_protocol::ThreadRevertedNotification;
use codex_app_server_protocol::ThreadSetNameParams;
use codex_app_server_protocol::ThreadSetNameResponse;
use codex_app_server_protocol::ThreadShellCommandParams;
use codex_app_server_protocol::ThreadShellCommandResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadTurnsListParams;
use codex_app_server_protocol::ThreadTurnsListResponse;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnItemsView;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::TurnSteerParams;
use codex_app_server_protocol::TurnSteerResponse;
use codex_app_server_protocol::UserInput;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeId;
use codex_change_history::ChangeRecord;
use codex_change_history::ChangeSourceKind;
use codex_change_history::FileSnapshot;
use codex_features::Feature;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::ThreadId;
use codex_protocol::openai_models::ModelServiceTier;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::MultiAgentVersion;
use codex_rollout::RolloutItem;
use codex_rollout::read_session_meta_line;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_absolute_path::test_support::PathExt;
use codex_utils_path_uri::LegacyAppPathString;
use core_test_support::responses;
use core_test_support::skip_if_remote;
use core_test_support::streaming_sse::StreamingSseChunk;
use core_test_support::streaming_sse::start_streaming_sse_server;
use pretty_assertions::assert_eq;
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::time::timeout;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;
use wiremock::matchers::path;

const DEFAULT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[test_case::test_case(false; "keep_edits")]
#[test_case::test_case(true; "revert_edits")]
#[tokio::test]
async fn thread_revert_can_keep_or_undo_retained_shell_captures(undo: bool) -> Result<()> {
    skip_if_remote!(Ok(()), "uses the app-server host shell and workspace");
    let provider = create_mock_responses_server_repeating_assistant("Saved answer").await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri()).write(codex_home.path())?;
    let workspace = TempDir::new()?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let ThreadStartResponse { thread, .. } = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(workspace.path().display().to_string()),
                ..Default::default()
            },
        })
        .await?;
    let thread_id = thread.id;
    let _: ThreadSetNameResponse = app
        .request(|request_id| ClientRequest::ThreadSetName {
            request_id,
            params: ThreadSetNameParams {
                thread_id: thread_id.clone(),
                name: "Captured edit rewind".into(),
            },
        })
        .await?;
    let mut turns = Vec::new();
    let prior_output = workspace.path().join("keep-me.txt");
    let mut prior_shell_turn = String::new();
    for text in ["Keep this history", "Remove this history"] {
        let completed = app
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: thread_id.clone(),
                input: vec![UserInput::Text {
                    text: text.into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            })
            .await?;
        turns.push(completed.turn.id);
        if turns.len() == 1 {
            let command = format!(
                "printf 'prior edit' > {}",
                shlex::try_quote(&prior_output.to_string_lossy())?
            );
            let (exit, turn) = run_rewind_shell_with_retained_edit(
                &mut app,
                codex_home.path(),
                &thread_id,
                command,
                &prior_output,
                None,
                Some(b"prior edit"),
            )
            .await?;
            assert_eq!(exit, 0);
            prior_shell_turn = turn;
        }
    }
    let output = workspace.path().join("rewind-me.txt");
    let command = format!(
        "printf 'captured edit' > {}",
        shlex::try_quote(&output.to_string_lossy())?
    );
    let (exit, captured_turn) = run_rewind_shell_with_retained_edit(
        &mut app,
        codex_home.path(),
        &thread_id,
        command,
        &output,
        None,
        Some(b"captured edit"),
    )
    .await?;
    assert_eq!(exit, 0);
    assert_eq!(std::fs::read_to_string(&output)?, "captured edit");

    // Make the retained shell execution and the next user message fall inside
    // the same clock second without depending on how quickly the host runs.
    let history_db = codex_state::open_thread_history_db(
        &codex_state::SqliteConfig::new_for_testing(codex_home.path().abs()),
    )
    .await?;
    let second: i64 = sqlx::query_scalar(
        "SELECT MAX(completed_at_ms) / 1000 FROM thread_items WHERE turn_id = ?",
    )
    .bind(&prior_shell_turn)
    .fetch_one(&history_db)
    .await?;
    for (turn_id, offset) in [(&prior_shell_turn, 100), (&captured_turn, 400)] {
        let wrote = sqlx::query(
            "UPDATE thread_items SET started_at_ms = ?, completed_at_ms = ? WHERE turn_id = ?",
        )
        .bind(second * 1000 + offset)
        .bind(second * 1000 + offset + 100)
        .bind(turn_id)
        .execute(&history_db)
        .await?;
        assert!(wrote.rows_affected() > 0);
    }
    let wrote = sqlx::query(
        "UPDATE thread_items SET created_at_ms = ? WHERE (turn_id, item_id) IN
         (SELECT turn_id, first_user_item_id FROM thread_turns WHERE turn_id = ?)",
    )
    .bind(second * 1000 + 300)
    .bind(&turns[1])
    .execute(&history_db)
    .await?;
    assert_eq!(wrote.rows_affected(), 1);
    let wrote = sqlx::query("UPDATE thread_turns SET started_at = ? WHERE turn_id = ?")
        .bind(second)
        .bind(&turns[1])
        .execute(&history_db)
        .await?;
    assert_eq!(wrote.rows_affected(), 1);
    drop(history_db);

    let preview = ThreadRevertPreviewParams {
        thread_id: thread_id.clone(),
        before_turn_id: turns[1].clone(),
        before_item_id: None,
    };
    let selection: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: preview.clone(),
        })
        .await?;
    assert_eq!(selection.reason, None);
    assert_eq!(selection.change_ids.len(), 1);
    let capture_dir = codex_protocol::shell_environment::change_history_path(
        codex_home.path(),
        ThreadId::from_string(&thread_id)?.into(),
    );
    let store = ChangeHistoryStore::open_existing(&capture_dir)?;
    let params = ThreadRevertParams {
        thread_id: thread_id.clone(),
        before_turn_id: turns[1].clone(),
        before_item_id: None,
        expected_task_files: None,
        leave_task_files_alone: false,
        expected_change_ids: undo.then_some(selection.change_ids.clone()),
    };

    if undo {
        let mut stale = params.clone();
        stale.expected_change_ids = Some(vec!["shell999999".to_string()]);
        assert!(
            rewind_error(&mut app, &stale)
                .await?
                .error
                .message
                .contains("Captured edits changed")
        );
        assert_eq!(std::fs::read_to_string(&output)?, "captured edit");

        std::fs::write(&output, "unrelated unsaved change")?;
        assert!(
            rewind_error(&mut app, &params)
                .await?
                .error
                .message
                .contains("drift")
        );
        assert_eq!(
            std::fs::read_to_string(&output)?,
            "unrelated unsaved change"
        );
        std::fs::write(&output, "captured edit")?;

        let previous: ChangeId = selection.change_ids[0].parse()?;
        let blocked = capture_dir.join("records").join(format!(
            "{}.json",
            ChangeId::new_unattributed(previous.number() + 1)?
        ));
        std::fs::create_dir(&blocked)?;
        let failure = rewind_error(&mut app, &params).await?;
        assert!(
            failure
                .error
                .message
                .contains("change history storage failure"),
            "{failure:?}"
        );
        assert_eq!(std::fs::read_to_string(&output)?, "captured edit");
        std::fs::remove_dir(&blocked)?;

        let sqlite = codex_state::SqliteConfig::new_for_testing(codex_home.path().abs());
        let pool = sqlite.open_read_write_pool(&sqlite.state_db_path()).await?;
        sqlx::query(
            "CREATE TRIGGER fail_rewind_cutover BEFORE UPDATE OF rollout_path ON threads
             WHEN OLD.rollout_path <> NEW.rollout_path
             BEGIN SELECT RAISE(FAIL, 'rewind history cutover fixture'); END",
        )
        .execute(&pool)
        .await?;
        let failure = rewind_error(&mut app, &params).await?;
        assert!(
            failure
                .error
                .message
                .contains("rewind history cutover fixture"),
            "{failure:?}"
        );
        assert_eq!(std::fs::read_to_string(&output)?, "captured edit");
        assert_eq!(
            store
                .list_entries()?
                .iter()
                .filter(|entry| { entry.source_kind == ChangeSourceKind::MchangesRevert })
                .count(),
            2,
            "undo and its compensation must both have run"
        );
        sqlx::query("DROP TRIGGER fail_rewind_cutover")
            .execute(&pool)
            .await?;
    }

    let _: ThreadRevertResponse = app
        .request(|request_id| ClientRequest::ThreadRevert { request_id, params })
        .await?;
    let kept: ThreadTurnsListResponse = app
        .request(|request_id| ClientRequest::ThreadTurnsList {
            request_id,
            params: ThreadTurnsListParams {
                defer_images: false,
                thread_id: thread_id.clone(),
                cursor: None,
                limit: Some(10),
                sort_direction: Some(SortDirection::Asc),
                items_view: Some(TurnItemsView::Summary),
            },
        })
        .await?;
    assert_eq!(
        kept.data
            .into_iter()
            .map(|turn| turn.id)
            .collect::<Vec<_>>(),
        vec![turns.remove(0), prior_shell_turn],
    );
    assert_eq!(std::fs::read_to_string(prior_output)?, "prior edit");
    if undo {
        assert!(
            !output.exists(),
            "Undo did not remove the captured creation"
        );
    } else {
        assert_eq!(std::fs::read_to_string(&output)?, "captured edit");

        // Keep removed the execution but not the file or its capture. Place the next
        // message in the same second to exercise the orphaned capture in preview.
        let ids = [selection.change_ids[0].parse()?];
        let [mut earlier]: [ChangeRecord; 1] =
            store
                .load_records(&ids)?
                .try_into()
                .map_err(|records: Vec<_>| {
                    anyhow::anyhow!("expected 1 record, got {}", records.len())
                })?;
        assert!(earlier.recorded_at_ms.is_some());
        let second = earlier.metadata.created_at * 1000;
        earlier.recorded_at_ms = Some(second + 100);
        std::fs::write(
            capture_dir
                .join("records")
                .join(format!("{}.json", earlier.id)),
            serde_json::to_vec(&earlier)?,
        )?;

        let next = app
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: thread_id.clone(),
                input: vec![UserInput::Text {
                    text: "A new message after Keep".into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            })
            .await?;
        let command = format!(
            "printf 'follow-up edit' > {}",
            shlex::try_quote(&output.to_string_lossy())?
        );
        let (exit, shell_turn) = run_rewind_shell_with_retained_edit(
            &mut app,
            codex_home.path(),
            &thread_id,
            command,
            &output,
            Some(b"captured edit"),
            Some(b"follow-up edit"),
        )
        .await?;
        assert_eq!(exit, 0);
        let history_db = codex_state::open_thread_history_db(
            &codex_state::SqliteConfig::new_for_testing(codex_home.path().abs()),
        )
        .await?;
        sqlx::query("UPDATE thread_items SET created_at_ms = ? WHERE turn_id = ?")
            .bind(second + 500)
            .bind(&next.turn.id)
            .execute(&history_db)
            .await?;
        sqlx::query("UPDATE thread_items SET started_at_ms = ? WHERE turn_id = ?")
            .bind(second + 600)
            .bind(shell_turn)
            .execute(&history_db)
            .await?;
        let follow_up: ThreadRevertPreviewResponse = app
            .request(|request_id| ClientRequest::ThreadRevertPreview {
                request_id,
                params: ThreadRevertPreviewParams {
                    thread_id: thread_id.clone(),
                    before_turn_id: next.turn.id.clone(),
                    before_item_id: None,
                },
            })
            .await?;
        assert_eq!(follow_up.reason, None);
        assert_eq!(follow_up.change_ids.len(), 1);
        let _: ThreadRevertResponse = app
            .request(|request_id| ClientRequest::ThreadRevert {
                request_id,
                params: ThreadRevertParams {
                    thread_id,
                    before_turn_id: next.turn.id,
                    before_item_id: None,
                    expected_task_files: None,
                    leave_task_files_alone: false,
                    expected_change_ids: Some(follow_up.change_ids),
                },
            })
            .await?;
        assert_eq!(std::fs::read_to_string(output)?, "captured edit");
    }
    Ok(())
}

#[tokio::test]
async fn thread_revert_accepts_net_zero_shell_captures() -> Result<()> {
    skip_if_remote!(Ok(()), "uses the app-server host shell and workspace");
    let provider = create_mock_responses_server_repeating_assistant("Saved answer").await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri()).write(codex_home.path())?;
    let workspace = TempDir::new()?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let ThreadStartResponse { thread, .. } = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(workspace.path().display().to_string()),
                ..Default::default()
            },
        })
        .await?;
    let completed = app
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Remove this history".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
    let file = workspace.path().join("net-zero.txt");
    let bytes = b"captured".as_slice();
    for (command, before, after) in [
        ("printf 'captured' > net-zero.txt", None, Some(bytes)),
        ("rm net-zero.txt", Some(bytes), None),
    ] {
        let (exit, _) = run_rewind_shell_with_retained_edit(
            &mut app,
            codex_home.path(),
            &thread.id,
            command.into(),
            &file,
            before,
            after,
        )
        .await?;
        assert_eq!(exit, 0);
    }
    std::fs::write(&file, "recreated outside the captured commands")?;

    let before_turn_id = completed.turn.id;
    let preview: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: ThreadRevertPreviewParams {
                thread_id: thread.id.clone(),
                before_turn_id: before_turn_id.clone(),
                before_item_id: None,
            },
        })
        .await?;
    assert_eq!(preview.reason, None);
    assert_eq!(preview.change_ids.len(), 2);
    let params = ThreadRevertParams {
        thread_id: thread.id,
        before_turn_id,
        before_item_id: None,
        expected_task_files: None,
        leave_task_files_alone: false,
        expected_change_ids: Some(preview.change_ids),
    };

    let sqlite = codex_state::SqliteConfig::new_for_testing(codex_home.path().abs());
    let pool = sqlite.open_read_write_pool(&sqlite.state_db_path()).await?;
    sqlx::query(
        "CREATE TRIGGER fail_rewind_cutover BEFORE UPDATE OF rollout_path ON threads
         WHEN OLD.rollout_path <> NEW.rollout_path
         BEGIN SELECT RAISE(FAIL, 'rewind history cutover fixture'); END",
    )
    .execute(&pool)
    .await?;
    let failure = rewind_error(&mut app, &params).await?;
    let message = &failure.error.message;
    assert!(
        message.contains("rewind history cutover fixture"),
        "{message}"
    );
    assert!(
        !message.contains("could not restore the workspace"),
        "{message}"
    );
    sqlx::query("DROP TRIGGER fail_rewind_cutover")
        .execute(&pool)
        .await?;
    let _: ThreadRevertResponse = app
        .request(|request_id| ClientRequest::ThreadRevert { request_id, params })
        .await?;
    assert_eq!(
        std::fs::read_to_string(file)?,
        "recreated outside the captured commands"
    );
    Ok(())
}

#[test_case::test_case(false; "complete_tree_including_ignored_child")]
#[test_case::test_case(true; "hard_linked_fs_write")]
#[tokio::test]
async fn thread_revert_uses_published_fs_and_shell_evidence(hard_linked: bool) -> Result<()> {
    skip_if_remote!(Ok(()), "uses the local executor and Git worktree");
    let workspace = TempDir::new()?;
    let root = workspace.path();
    let init = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["init", "--quiet"])
        .current_dir(root)
        .output()?;
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    std::fs::create_dir(root.join("tree"))?;
    std::fs::write(root.join("tree/data"), b"\xff\0before")?;
    std::fs::write(root.join(".ignore"), "private\n")?;
    std::fs::write(root.join("tree/private"), b"captured-ignored")?;
    std::fs::write(root.join("shell.bin"), b"\x80\0original")?;
    if hard_linked {
        std::fs::write(root.join("shared"), b"before")?;
        std::fs::hard_link(root.join("shared"), root.join("second-name"))?;
    }
    let fs_step = if hard_linked {
        r#"await fs.writeFile("shared", "changed");"#
    } else {
        r#"await fs.rm("tree", {recursive:true});"#
    };
    let script = format!(
        r#"{fs_step}
           const run = await tools.exec_command({{cmd:"printf '\\0changed' > shell.bin; printf 'shell-ignored' > private; read answer; exit 7", tty:true}});
           const during = await tools.exec_command({{cmd:"mchanges --list"}});
           if (!during.output.includes("agent_fs") || during.output.includes("git_shell")) throw Error(during.output);
           const done = await tools.write_stdin({{session_id:run.session_id, chars:"finish\n"}});
           if (done.exit_code !== 7) throw Error(JSON.stringify(done));"#
    );

    let provider = responses::start_mock_server().await;
    responses::mount_sse_sequence(
        &provider,
        vec![
            responses::sse(vec![
                responses::ev_custom_tool_call("edit", "exec", &script),
                responses::ev_completed("edit-complete"),
            ]),
            responses::sse_completed("turn-done"),
        ],
    )
    .await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri())
        .enable_feature(Feature::CodeModeOnly)
        .with_sandbox_mode("workspace-write")
        .write(codex_home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let started: ThreadStartResponse = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(root.display().to_string()),
                ..Default::default()
            },
        })
        .await?;
    let thread = started.thread;
    let turn = app
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Remove the tree and change the binary".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?
        .turn;
    if hard_linked {
        assert_eq!(std::fs::read(root.join("second-name"))?, b"changed");
    } else {
        assert!(!root.join("tree").exists());
    }
    assert_eq!(std::fs::read(root.join("shell.bin"))?, b"\0changed");
    assert_eq!(std::fs::read(root.join("private"))?, b"shell-ignored");

    let store =
        ChangeHistoryStore::open_existing(codex_protocol::shell_environment::change_history_path(
            codex_home.path(),
            ThreadId::from_string(&thread.id)?.into(),
        ))?;
    let entries = store.list_entries()?;
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.source_kind)
            .collect::<Vec<_>>(),
        [ChangeSourceKind::AgentFs, ChangeSourceKind::GitShell]
    );
    assert_eq!(entries[1].exit_code, Some(7));
    let ids: Vec<_> = entries.iter().map(|entry| entry.id.to_string()).collect();
    let preview: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: ThreadRevertPreviewParams {
                thread_id: thread.id.clone(),
                before_turn_id: turn.id.clone(),
                before_item_id: None,
            },
        })
        .await?;
    let revert = ThreadRevertParams {
        thread_id: thread.id,
        before_turn_id: turn.id,
        before_item_id: None,
        expected_task_files: None,
        leave_task_files_alone: false,
        expected_change_ids: Some(ids.clone()),
    };
    if hard_linked {
        assert!(preview.change_ids.is_empty());
        assert!(preview.reason.is_some());
        rewind_error(&mut app, &revert).await?;
        assert_eq!(std::fs::read(root.join("second-name"))?, b"changed");
        assert_eq!(std::fs::read(root.join("shell.bin"))?, b"\0changed");
    } else {
        assert_eq!(preview.reason, None);
        assert_eq!(preview.change_ids, ids);
        let _: ThreadRevertResponse = app
            .request(|request_id| ClientRequest::ThreadRevert {
                request_id,
                params: revert,
            })
            .await?;
        assert_eq!(std::fs::read(root.join("tree/data"))?, b"\xff\0before");
        assert_eq!(
            std::fs::read(root.join("tree/private"))?,
            b"captured-ignored"
        );
        assert_eq!(std::fs::read(root.join("shell.bin"))?, b"\x80\0original");
        // Git shell capture still honors .ignore, so shell-written private is untouched.
        assert_eq!(std::fs::read(root.join("private"))?, b"shell-ignored");
    }
    Ok(())
}

#[tokio::test]
async fn thread_revert_ignores_retained_binary_only_and_ephemeral_binary_captures() -> Result<()> {
    skip_if_remote!(Ok(()), "uses the app-server host shell and workspace");
    let provider = create_mock_responses_server_repeating_assistant("Saved answer").await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri()).write(codex_home.path())?;
    let workspace = TempDir::new()?;
    let ephemeral_dir = TempDir::new()?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let ThreadStartResponse { thread, .. } = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(workspace.path().display().to_string()),
                ..Default::default()
            },
        })
        .await?;
    let completed = app
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Turn with retained binary captures".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
    let before_turn_id = completed.turn.id;

    // Seed a retained binary-only capture whose on-disk bytes later drift.
    let binary_only_file = workspace.path().join("logs.sqlite-shm");
    std::fs::write(&binary_only_file, b"SQLite format 3\0drifted")?;
    let capture_dir = codex_protocol::shell_environment::change_history_path(
        codex_home.path(),
        ThreadId::from_string(&thread.id)?.into(),
    );
    let store = ChangeHistoryStore::open(&capture_dir)?;
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let binary_only_record = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: before_turn_id.clone(),
            call_id: "retained-binary-only-call".into(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 60,
            exit_code: Some(0),
            summary: Some("sqlite runtime sidecar".into()),
        },
        vec![codex_change_history::PendingFileChange {
            rel_path: "logs.sqlite-shm".into(),
            abs_path: binary_only_file.clone(),
            moved_from: None,
            before: codex_change_history::FileSnapshot::Missing,
            after: codex_change_history::FileSnapshot::Present(b"SQLite format 3\0old".to_vec()),
            coverage: codex_change_history::CoverageStatus::Complete,
            scope: codex_change_history::ChangeScope::Workspace,
        }],
    )?;

    // With only the retained binary-only capture, rewind preview reports no edits
    // rather than failing with a drift conflict on the drifted binary file.
    let binary_only_preview: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: ThreadRevertPreviewParams {
                thread_id: thread.id.clone(),
                before_turn_id: before_turn_id.clone(),
                before_item_id: None,
            },
        })
        .await?;
    assert!(binary_only_preview.change_ids.is_empty());
    assert_eq!(
        binary_only_preview.reason.as_deref(),
        Some("No captured edits to revert")
    );

    // Record a real shell edit so we have a retained execution item in history.
    let real_file = workspace.path().join("real-edit.txt");
    let command = format!(
        "printf 'real edit' > {}",
        shlex::try_quote(&real_file.to_string_lossy())?
    );
    let (exit, _) = run_rewind_shell_with_retained_edit(
        &mut app,
        codex_home.path(),
        &thread.id,
        command,
        &real_file,
        None,
        Some(b"real edit"),
    )
    .await?;
    assert_eq!(exit, 0);
    assert_eq!(std::fs::read_to_string(&real_file)?, "real edit");

    let shell_record = store
        .load_records(
            &store
                .list_entries()?
                .into_iter()
                .filter(|entry| entry.id != binary_only_record.id)
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
        )?
        .into_iter()
        .next()
        .expect("shell edit record");

    // A workspace directory receipt does not turn temporary bytes into a rewind target.
    let scratch_file = ephemeral_dir.path().join("scratch.txt");
    let directory = workspace.path().join("receipt-only");
    let command = format!(
        "mkdir {} && printf scratch > {}",
        shlex::try_quote(&directory.to_string_lossy())?,
        shlex::try_quote(&scratch_file.to_string_lossy())?
    );
    let (exit, _) = run_rewind_shell(&mut app, &thread.id, command).await?;
    assert_eq!(exit, 0);

    // Seed a mixed capture associated with the retained execution containing both a
    // workspace text file and a drifted ephemeral binary file.
    let mixed_text_file = workspace.path().join("mixed-text.txt");
    std::fs::write(&mixed_text_file, "mixed text\n")?;
    let ephemeral_binary_file = ephemeral_dir.path().join("scratch.bin");
    std::fs::write(&ephemeral_binary_file, b"\x7fELF\xff\xff\xff\xff")?;
    let mixed_record = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: shell_record.metadata.turn_id.clone(),
            call_id: shell_record.metadata.call_id.clone(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 61,
            exit_code: Some(0),
            summary: Some("mixed workspace text and tmp binary".into()),
        },
        vec![
            codex_change_history::PendingFileChange {
                rel_path: "mixed-text.txt".into(),
                abs_path: mixed_text_file.clone(),
                moved_from: None,
                before: codex_change_history::FileSnapshot::Missing,
                after: codex_change_history::FileSnapshot::Present(b"mixed text\n".to_vec()),
                coverage: codex_change_history::CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            },
            codex_change_history::PendingFileChange {
                rel_path: ephemeral_binary_file.display().to_string(),
                abs_path: ephemeral_binary_file.clone(),
                moved_from: None,
                before: codex_change_history::FileSnapshot::Missing,
                after: codex_change_history::FileSnapshot::Present(
                    b"\x7fELF\x02\x01\x01\x00".to_vec(),
                ),
                coverage: codex_change_history::CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Ephemeral,
            },
        ],
    )?;

    // Seed a split-history path: a retained binary deletion of `report` followed by a
    // text creation at the same path. Rewind must exclude `report` from both records
    // so it does not delete the live text file using the creation's missing baseline.
    let split_report_file = workspace.path().join("report");
    std::fs::write(&split_report_file, "plain text report\n")?;
    let split_binary_delete = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: shell_record.metadata.turn_id.clone(),
            call_id: shell_record.metadata.call_id.clone(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 62,
            exit_code: Some(0),
            summary: Some("remove binary report".into()),
        },
        vec![codex_change_history::PendingFileChange {
            rel_path: "report".into(),
            abs_path: split_report_file.clone(),
            moved_from: None,
            before: codex_change_history::FileSnapshot::Present(
                b"\x7fELF\x02\x01\x01\x00".to_vec(),
            ),
            after: codex_change_history::FileSnapshot::Missing,
            coverage: codex_change_history::CoverageStatus::Complete,
            scope: codex_change_history::ChangeScope::Workspace,
        }],
    )?;
    let split_text_create = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: shell_record.metadata.turn_id.clone(),
            call_id: shell_record.metadata.call_id.clone(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 63,
            exit_code: Some(0),
            summary: Some("write text report".into()),
        },
        vec![codex_change_history::PendingFileChange {
            rel_path: "report".into(),
            abs_path: split_report_file.clone(),
            moved_from: None,
            before: codex_change_history::FileSnapshot::Missing,
            after: codex_change_history::FileSnapshot::Present(b"plain text report\n".to_vec()),
            coverage: codex_change_history::CoverageStatus::Complete,
            scope: codex_change_history::ChangeScope::Workspace,
        }],
    )?;

    // Seed a retained binary deletion followed by a text rename into that path:
    // both the destination write and the separate source deletion must be excluded
    // so rewind does not recreate `draft.txt` while leaving `moved-report` in place.
    let rename_src_file = workspace.path().join("draft.txt");
    let rename_dest_file = workspace.path().join("moved-report");
    std::fs::write(&rename_dest_file, "renamed draft\n")?;
    let rename_binary_delete = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: shell_record.metadata.turn_id.clone(),
            call_id: shell_record.metadata.call_id.clone(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 64,
            exit_code: Some(0),
            summary: Some("remove binary moved-report".into()),
        },
        vec![codex_change_history::PendingFileChange {
            rel_path: "moved-report".into(),
            abs_path: rename_dest_file.clone(),
            moved_from: None,
            before: codex_change_history::FileSnapshot::Present(
                b"\x7fELF\x02\x01\x01\x00".to_vec(),
            ),
            after: codex_change_history::FileSnapshot::Missing,
            coverage: codex_change_history::CoverageStatus::Complete,
            scope: codex_change_history::ChangeScope::Workspace,
        }],
    )?;
    let rename_into_binary_path = store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread.id.clone(),
            session_id: thread.id.clone(),
            turn_id: shell_record.metadata.turn_id.clone(),
            call_id: shell_record.metadata.call_id.clone(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: now_secs + 65,
            exit_code: Some(0),
            summary: Some("rename draft.txt to moved-report".into()),
        },
        vec![
            codex_change_history::PendingFileChange {
                rel_path: "draft.txt".into(),
                abs_path: rename_src_file.clone(),
                moved_from: None,
                before: codex_change_history::FileSnapshot::Present(b"renamed draft\n".to_vec()),
                after: codex_change_history::FileSnapshot::Missing,
                coverage: codex_change_history::CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            },
            codex_change_history::PendingFileChange {
                rel_path: "moved-report".into(),
                abs_path: rename_dest_file.clone(),
                moved_from: Some("draft.txt".into()),
                before: codex_change_history::FileSnapshot::Missing,
                after: codex_change_history::FileSnapshot::Present(b"renamed draft\n".to_vec()),
                coverage: codex_change_history::CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            },
        ],
    )?;

    let preview: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: ThreadRevertPreviewParams {
                thread_id: thread.id.clone(),
                before_turn_id: before_turn_id.clone(),
                before_item_id: None,
            },
        })
        .await?;
    assert_eq!(preview.reason, None);
    assert_eq!(preview.change_ids.len(), 2);
    assert!(
        !preview
            .change_ids
            .contains(&binary_only_record.id.to_string())
    );
    assert!(
        !preview
            .change_ids
            .contains(&split_binary_delete.id.to_string())
    );
    assert!(
        !preview
            .change_ids
            .contains(&split_text_create.id.to_string())
    );
    assert!(
        !preview
            .change_ids
            .contains(&rename_binary_delete.id.to_string())
    );
    assert!(
        !preview
            .change_ids
            .contains(&rename_into_binary_path.id.to_string())
    );
    assert!(preview.change_ids.contains(&shell_record.id.to_string()));
    assert!(preview.change_ids.contains(&mixed_record.id.to_string()));

    let _: ThreadRevertResponse = app
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: ThreadRevertParams {
                thread_id: thread.id,
                before_turn_id,
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: Some(preview.change_ids),
            },
        })
        .await?;
    assert!(directory.is_dir());
    assert_eq!(std::fs::read_to_string(&scratch_file)?, "scratch");
    assert!(!real_file.exists());
    assert!(!mixed_text_file.exists());
    assert_eq!(
        std::fs::read_to_string(&split_report_file)?,
        "plain text report\n"
    );
    assert!(!rename_src_file.exists());
    assert_eq!(
        std::fs::read_to_string(&rename_dest_file)?,
        "renamed draft\n"
    );
    assert_eq!(
        std::fs::read(&binary_only_file)?,
        b"SQLite format 3\0drifted"
    );
    assert_eq!(
        std::fs::read(&ephemeral_binary_file)?,
        b"\x7fELF\xff\xff\xff\xff"
    );
    Ok(())
}

async fn rewind_error(
    app: &mut TestAppServer,
    params: &ThreadRevertParams,
) -> Result<JSONRPCError> {
    let id = app
        .send_request("thread/revert", Some(serde_json::to_value(params)?))
        .await?;
    timeout(
        DEFAULT_READ_TIMEOUT,
        app.read_stream_until_error_message(RequestId::Integer(id)),
    )
    .await?
}

async fn run_rewind_shell(
    app: &mut TestAppServer,
    thread_id: &str,
    command: String,
) -> Result<(i32, ItemCompletedNotification)> {
    let _: ThreadShellCommandResponse = app
        .request(|request_id| ClientRequest::ThreadShellCommand {
            request_id,
            params: ThreadShellCommandParams {
                thread_id: thread_id.to_string(),
                command: command.clone(),
                timeout_ms: None,
            },
        })
        .await?;
    let completed = timeout(
        DEFAULT_READ_TIMEOUT,
        app.read_stream_until_matching_notification("completed user shell command", |event| {
            event.method == "item/completed"
                && event.params.as_ref().is_some_and(|params| {
                    params["threadId"] == thread_id
                        && params["item"]["type"] == "commandExecution"
                        && params["item"]["source"] == "userShell"
                        && params["item"]["command"]
                            .as_str()
                            .is_some_and(|observed| observed.contains(&command))
                })
        }),
    )
    .await??;
    let completed: ItemCompletedNotification =
        serde_json::from_value(completed.params.expect("matched completion has parameters"))?;
    let ThreadItemPayload::CommandExecution {
        source: CommandExecutionSource::UserShell,
        exit_code: Some(exit_code),
        ..
    } = completed.item.payload
    else {
        anyhow::bail!("expected completed user shell item");
    };
    timeout(
        DEFAULT_READ_TIMEOUT,
        app.read_stream_until_matching_notification("user shell turn settled", |event| {
            event.method == "turn/completed"
                && event.params.as_ref().is_some_and(|params| {
                    params["threadId"] == thread_id && params["turn"]["id"] == completed.turn_id
                })
        }),
    )
    .await??;
    Ok((exit_code, completed))
}

async fn run_rewind_shell_with_retained_edit(
    app: &mut TestAppServer,
    codex_home: &std::path::Path,
    thread_id: &str,
    command: String,
    path: &std::path::Path,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
) -> Result<(i32, String)> {
    let (exit, completed) = run_rewind_shell(app, thread_id, command.clone()).await?;
    let workspace = path.parent().expect("fixture workspace");
    let store = ChangeHistoryStore::open(codex_protocol::shell_environment::change_history_path(
        codex_home,
        ThreadId::from_string(thread_id)?.into(),
    ))?;
    let snapshot = |bytes: Option<&[u8]>| {
        bytes.map_or(FileSnapshot::Missing, |bytes| {
            FileSnapshot::Present(bytes.to_vec())
        })
    };
    store.record_change(
        codex_change_history::ChangeMetadata {
            thread_id: thread_id.to_owned(),
            session_id: thread_id.to_owned(),
            turn_id: completed.turn_id.clone(),
            call_id: completed.item.id().to_owned(),
            author: Some(codex_change_history::ChangeAuthor::Unattributed),
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.to_owned(),
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs() as i64,
            exit_code: Some(exit),
            summary: Some(command),
        },
        vec![codex_change_history::PendingFileChange {
            rel_path: path
                .file_name()
                .expect("fixture filename")
                .to_string_lossy()
                .into_owned(),
            abs_path: path.to_owned(),
            moved_from: None,
            before: snapshot(before),
            after: snapshot(after),
            coverage: codex_change_history::CoverageStatus::Complete,
            scope: codex_change_history::ChangeScope::Workspace,
        }],
    )?;
    Ok((exit, completed.turn_id))
}

#[test_case::test_case(None; "default_paginated")]
#[test_case::test_case(Some(ThreadHistoryMode::Legacy); "explicit_legacy")]
#[tokio::test]
async fn thread_revert_rejects_ephemeral_without_losing_context(
    history_mode: Option<ThreadHistoryMode>,
) -> Result<()> {
    let server = create_mock_responses_server_repeating_assistant("Remembered answer").await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(codex_home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;
    let ThreadStartResponse { thread, .. } = mcp
        .start_thread(ThreadStartParams {
            ephemeral: Some(true),
            history_mode,
            ..Default::default()
        })
        .await?;
    let completed = mcp
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Remember this task".to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
    let request_id = mcp
        .send_request(
            "thread/revert",
            Some(serde_json::to_value(ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: completed.turn.id,
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            })?),
        )
        .await?;
    let error = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(request_id)),
    )
    .await??;
    assert_eq!(
        error.error,
        codex_app_server_protocol::JSONRPCErrorError {
            code: -32600,
            message: "ephemeral threads do not support thread/revert".to_string(),
            data: None,
        }
    );
    mcp.start_turn_and_wait_for_completion(TurnStartParams {
        thread_id: thread.id,
        input: vec![UserInput::Text {
            text: "Continue".to_string(),
            text_elements: Vec::new(),
        }],
        ..Default::default()
    })
    .await?;
    let requests = server.received_requests().await.expect("response requests");
    let followup = requests
        .iter()
        .rev()
        .find(|request| request.url.path().ends_with("/responses"))
        .expect("followup request")
        .body_json::<Value>()?;
    let input = followup["input"].as_array().expect("model input");
    for (role, text) in [
        ("user", "Remember this task"),
        ("assistant", "Remembered answer"),
    ] {
        assert!(
            input.iter().any(|item| item["role"] == role
                && item["content"]
                    .as_array()
                    .is_some_and(|content| content.iter().any(|part| part["text"] == text))),
            "missing prior {role} message from followup: {followup}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn thread_revert_preserves_fork_cutoff_after_cold_resume() -> Result<()> {
    let server = create_mock_responses_server_repeating_assistant("Done").await;
    let codex_home = TempDir::new()?;
    let updated_workspace = TempDir::new()?;
    let saved_cwd = AbsolutePathBuf::from_absolute_path(updated_workspace.path().canonicalize()?)?
        .into_path_buf();
    let extra_workspace = TempDir::new()?;
    let saved_roots = vec![
        AbsolutePathBuf::from_absolute_path(&saved_cwd)?,
        AbsolutePathBuf::from_absolute_path(extra_workspace.path().canonicalize()?)?,
    ];
    MockResponsesConfig::new(&server.uri()).write(codex_home.path())?;
    // This fixture checks host-native cwd and workspace restoration across fork and revert.
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;
    let ThreadStartResponse { thread: parent, .. } = mcp
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                history_mode: Some(ThreadHistoryMode::Paginated),
                ..Default::default()
            },
        })
        .await?;
    let mut parent_turns = Vec::new();
    for text in ["parent first", "parent second"] {
        let completed = mcp
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: parent.id.clone(),
                cwd: Some(parent.cwd.as_path().to_path_buf()),
                input: vec![UserInput::Text {
                    text: text.to_string(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            })
            .await?;
        parent_turns.push(completed.turn.id);
    }
    let ThreadForkResponse { thread: child, .. } = mcp
        .request(|request_id| ClientRequest::ThreadFork {
            request_id,
            params: ThreadForkParams {
                thread_id: parent.id.clone(),
                cwd: Some(codex_home.path().to_string_lossy().into_owned()),
                ..Default::default()
            },
        })
        .await?;
    let child_meta = read_session_meta_line(child.path.as_ref().expect("child rollout"))
        .await?
        .meta;
    let fork_cutoff = child_meta
        .history_base
        .expect("fork history base")
        .end_ordinal_exclusive;
    assert_eq!(child_meta.forked_from_ordinal_exclusive, Some(fork_cutoff));
    let inherited_revert_cutoff =
        std::fs::read_to_string(parent.path.as_ref().expect("parent rollout"))?
            .lines()
            .map(codex_rollout::parse_rollout_line)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find_map(|line| match line.item {
                RolloutItem::EventMsg(EventMsg::TurnStarted(turn))
                    if turn.turn_id == parent_turns[1] =>
                {
                    line.ordinal
                }
                _ => None,
            })
            .expect("inherited turn start ordinal");
    let mut child_turns = Vec::new();
    for (text, runtime_workspace_roots) in [
        ("child first", None),
        ("child second", Some(saved_roots.clone())),
    ] {
        let completed = mcp
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: child.id.clone(),
                cwd: Some(saved_cwd.clone()),
                runtime_workspace_roots,
                input: vec![UserInput::Text {
                    text: text.to_string(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            })
            .await?;
        child_turns.push(completed.turn.id);
    }

    // First revert within the child, then revert into its inherited parent history.
    for (before_turn_id, expected_cutoff) in [
        (child_turns[1].clone(), fork_cutoff),
        (parent_turns[1].clone(), inherited_revert_cutoff),
    ] {
        let ThreadRevertResponse {
            thread: reverted, ..
        } = mcp
            .request(|request_id| ClientRequest::ThreadRevert {
                request_id,
                params: ThreadRevertParams {
                    thread_id: child.id.clone(),
                    before_turn_id,
                    before_item_id: None,
                    expected_task_files: None,
                    leave_task_files_alone: false,
                    expected_change_ids: None,
                },
            })
            .await?;
        let meta = read_session_meta_line(reverted.path.as_ref().expect("reverted rollout"))
            .await?
            .meta;
        assert_eq!(meta.forked_from_ordinal_exclusive, Some(expected_cutoff));
        if expected_cutoff == fork_cutoff {
            assert!(
                meta.history_base
                    .expect("child revert base")
                    .end_ordinal_exclusive
                    > fork_cutoff
            );
        }

        mcp.shutdown_gracefully().await?;
        mcp = TestAppServer::builder()
            .with_codex_home(codex_home.path())
            .without_auto_env()
            .build()
            .await?;
        initialize_experimental(&mut mcp).await?;
        let ThreadResumeResponse {
            cwd,
            runtime_workspace_roots,
            ..
        } = mcp
            .request(|request_id| ClientRequest::ThreadResume {
                request_id,
                params: ThreadResumeParams {
                    thread_id: child.id.clone(),
                    ..Default::default()
                },
            })
            .await?;
        assert_eq!(
            (cwd.as_path(), runtime_workspace_roots),
            (
                saved_cwd.as_path(),
                LegacyAppPathString::from_abs_paths(&saved_roots)
            )
        );
        mcp.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: child.id.clone(),
            input: vec![UserInput::Text {
                text: "continue after revert and cold resume".to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
        let requests = server.received_requests().await.expect("response requests");
        let body = requests
            .iter()
            .rev()
            .find(|request| request.url.path().ends_with("/responses"))
            .expect("resumed model request")
            .body_json::<Value>()?;
        let metadata: Value = serde_json::from_str(
            body["client_metadata"]["x-codex-turn-metadata"]
                .as_str()
                .expect("turn metadata"),
        )?;
        assert_eq!(
            (
                metadata["forked_from_thread_id"].as_str(),
                metadata["forked_from_ordinal_exclusive"].as_u64()
            ),
            (Some(parent.id.as_str()), Some(expected_cutoff))
        );
    }
    Ok(())
}

#[tokio::test]
async fn thread_revert_replaces_paginated_history_before_turn() -> Result<()> {
    let server = MockServer::start().await;
    let mut model = model_info_from_slug("gpt-5.5");
    model.service_tiers.push(ModelServiceTier {
        id: "priority".to_string(),
        name: "Priority".to_string(),
        description: "Priority processing".to_string(),
    });
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(/*s*/ 200).set_body_json(ModelsResponse {
                models: vec![model],
            }),
        )
        .mount(&server)
        .await;
    let response_mock =
        responses::mount_sse_sequence(&server, vec![responses::sse_completed("done"); 3]).await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri())
        .with_model("gpt-5.5")
        .enable_feature(Feature::FastMode)
        .write(codex_home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;

    let ThreadStartResponse { thread, .. } = mcp
        .start_thread(ThreadStartParams {
            history_mode: Some(ThreadHistoryMode::Paginated),
            service_tier: Some(Some("priority".to_string())),
            ..Default::default()
        })
        .await?;
    let stale_rollout_path = thread.path.clone().expect("thread rollout path");
    let mut turn_ids = Vec::new();
    for text in ["first", "second"] {
        let completed = mcp
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: text.to_string(),
                    text_elements: Vec::new(),
                }],
                model: (text == "second").then_some("gpt-daybreak-blue-latest".to_string()),
                ..Default::default()
            })
            .await?;
        turn_ids.push(completed.turn.id);
    }
    let away: ThreadAwayModeResponse = mcp
        .request(|request_id| ClientRequest::ThreadAwayMode {
            request_id,
            params: ThreadAwayModeParams {
                thread_id: thread.id.clone(),
                action: ThreadAwayModeAction::Toggle,
            },
        })
        .await?;
    assert!(away.state.enabled);

    let ThreadRevertResponse {
        thread: reverted_thread,
        turns_backwards_cursor,
        items_backwards_cursor,
    } = mcp
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: turn_ids[1].clone(),
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            },
        })
        .await?;
    let reverted: ThreadRevertedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/reverted"),
    )
    .await??;
    assert_eq!(reverted.thread_id, thread.id);
    let retained: ThreadAwayModeResponse = mcp
        .request(|request_id| ClientRequest::ThreadAwayMode {
            request_id,
            params: ThreadAwayModeParams {
                thread_id: thread.id.clone(),
                action: ThreadAwayModeAction::Read,
            },
        })
        .await?;
    assert_eq!(retained, away);

    assert_eq!(reverted_thread.id, thread.id);
    let replacement_path = reverted_thread.path.as_ref().expect("replacement rollout");
    assert_eq!(
        read_session_meta_line(replacement_path.as_path())
            .await?
            .meta
            .multi_agent_version,
        Some(MultiAgentVersion::V2)
    );
    assert!(reverted_thread.turns.is_empty());
    assert!(items_backwards_cursor.is_some());
    assert_eq!(
        turn_ids_from_cursor(
            &mut mcp,
            &thread.id,
            turns_backwards_cursor,
            /*sort_direction*/ None,
        )
        .await?,
        turn_ids[..1]
    );
    let ThreadItemsListResponse {
        data: reverted_items,
        ..
    } = mcp
        .request(|request_id| ClientRequest::ThreadItemsList {
            request_id,
            params: ThreadItemsListParams {
                defer_images: false,
                thread_id: thread.id.clone(),
                turn_id: None,
                cursor: items_backwards_cursor.map(ThreadItemsListCursor::Opaque),
                limit: None,
                sort_direction: None,
                defer_output: None,
            },
        })
        .await?;
    assert!(!reverted_items.is_empty());
    assert!(
        reverted_items
            .iter()
            .all(|item| item.turn_id == turn_ids[0])
    );

    mcp.shutdown_gracefully().await?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;
    let stale_resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            path: Some(stale_rollout_path),
            ..Default::default()
        })
        .await?;
    let stale_resume_error: JSONRPCError = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(stale_resume_id)),
    )
    .await??;
    assert!(
        stale_resume_error.error.message.contains("stale path")
            && stale_resume_error
                .error
                .message
                .contains("omit path and resume by thread id"),
        "unexpected resume error: {}",
        stale_resume_error.error.message,
    );
    let resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            ..Default::default()
        })
        .await?;
    let _: ThreadResumeResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(resume_id)).await??;
    let invalid_revert_id = mcp
        .send_raw_request(
            "thread/revert",
            Some(serde_json::to_value(ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: "missing-turn".to_string(),
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            })?),
        )
        .await?;
    let invalid_revert_error: JSONRPCError = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(invalid_revert_id)),
    )
    .await??;
    assert_eq!(
        invalid_revert_error.error.message,
        "turn not found: missing-turn"
    );

    let third_turn = mcp
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "third".to_string(),
                text_elements: Vec::new(),
            }],
            model: Some("gpt-5.5".to_string()),
            ..Default::default()
        })
        .await?;
    let body = response_mock
        .last_request()
        .expect("third turn request")
        .body_json();
    assert_eq!(body["service_tier"], "priority");
    let model_input = body["input"].clone();
    let model_input = serde_json::to_string(&model_input)?;
    assert!(model_input.contains(r#""text":"first""#));
    assert!(!model_input.contains(r#""text":"second""#));
    assert!(model_input.contains(r#""text":"third""#));
    assert_eq!(
        turn_ids_from_cursor(
            &mut mcp,
            &thread.id,
            /*cursor*/ None,
            Some(SortDirection::Asc),
        )
        .await?,
        vec![turn_ids[0].clone(), third_turn.turn.id]
    );
    Ok(())
}

#[tokio::test]
async fn thread_revert_interrupts_active_turn_and_keeps_thread_loaded() -> Result<()> {
    let home = TempDir::new()?;
    let (hold, gate) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        rewind_provider_reply("first")?,
        vec![StreamingSseChunk {
            gate: Some(gate),
            body: responses::sse_completed("blocked"),
        }],
        rewind_provider_reply("third")?,
    ])
    .await;
    MockResponsesConfig::new(server.uri()).write(home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home.path())
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;

    let ThreadStartResponse { thread, .. } = mcp
        .start_thread(ThreadStartParams {
            history_mode: Some(ThreadHistoryMode::Paginated),
            ..Default::default()
        })
        .await?;
    let first_turn = mcp
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "first".to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;

    let TurnStartResponse { turn: active_turn } = mcp
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: "sleep".to_string(),
                    text_elements: Vec::new(),
                }],
                model: Some("mock-model".to_string()),
                effort: Some(ReasoningEffort::Medium),
                approval_policy: Some(AskForApproval::Never),
                ..Default::default()
            },
        })
        .await?;
    // The second model request is active and cannot complete until its gate opens.
    timeout(DEFAULT_READ_TIMEOUT, server.wait_for_request_count(2)).await?;

    let ThreadRevertResponse {
        thread: reverted_thread,
        turns_backwards_cursor,
        items_backwards_cursor,
    } = mcp
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: active_turn.id.clone(),
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            },
        })
        .await?;
    let completed: TurnCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("turn/completed"),
    )
    .await??;
    assert_eq!(completed.thread_id, thread.id);
    assert_eq!(completed.turn.id, active_turn.id);
    assert_eq!(completed.turn.status, TurnStatus::Interrupted);
    drop(hold);
    assert!(reverted_thread.turns.is_empty());
    assert!(items_backwards_cursor.is_some());
    assert_eq!(
        turn_ids_from_cursor(
            &mut mcp,
            &thread.id,
            turns_backwards_cursor,
            /*sort_direction*/ None,
        )
        .await?,
        vec![first_turn.turn.id]
    );

    let resumed: ThreadResumeResponse = mcp
        .request(|request_id| ClientRequest::ThreadResume {
            request_id,
            params: ThreadResumeParams {
                thread_id: thread.id.clone(),
                ..Default::default()
            },
        })
        .await?;
    assert_eq!(resumed.approval_policy, AskForApproval::Never);

    mcp.start_turn_and_wait_for_completion(TurnStartParams {
        thread_id: thread.id,
        input: vec![UserInput::Text {
            text: "third".to_string(),
            text_elements: Vec::new(),
        }],
        ..Default::default()
    })
    .await?;
    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn thread_revert_before_steered_user_message_preserves_prefix_and_model_context() -> Result<()>
{
    let home = TempDir::new()?;
    let (release, gate) = oneshot::channel();
    let (server, _) = start_streaming_sse_server(vec![
        vec![StreamingSseChunk {
            gate: Some(gate),
            body: responses::sse(vec![
                responses::ev_response_created("pause"),
                // A tool result queues another model request with the steered input.
                responses::ev_custom_tool_call("call_pause", "exec", "text('continue')"),
                responses::ev_completed("pause"),
            ]),
        }],
        rewind_provider_reply("Steered reply")?,
        rewind_provider_reply("Post-revert reply")?,
    ])
    .await;
    MockResponsesConfig::new(server.uri()).write(home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home.path())
        .build()
        .await?;
    initialize_experimental(&mut mcp).await?;

    let ThreadStartResponse { thread, .. } = mcp
        .start_thread(ThreadStartParams {
            history_mode: Some(ThreadHistoryMode::Paginated),
            ..Default::default()
        })
        .await?;

    let _: ThreadSetNameResponse = mcp
        .request(|request_id| ClientRequest::ThreadSetName {
            request_id,
            params: ThreadSetNameParams {
                thread_id: thread.id.clone(),
                name: "Rewind steered history".into(),
            },
        })
        .await?;

    let TurnStartResponse { turn: active_turn } = mcp
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: "Manage your own work".to_string(),
                    text_elements: Vec::new(),
                }],
                model: Some("mock-model".to_string()),
                effort: Some(ReasoningEffort::Medium),
                ..Default::default()
            },
        })
        .await?;

    timeout(DEFAULT_READ_TIMEOUT, server.wait_for_request_count(1)).await?;

    let steer: TurnSteerResponse = mcp
        .request(|request_id| ClientRequest::TurnSteer {
            request_id,
            params: TurnSteerParams {
                thread_id: thread.id.clone(),
                client_user_message_id: None,
                input: vec![UserInput::Text {
                    text: "Eliminate it then".to_string(),
                    text_elements: Vec::new(),
                }],
                responsesapi_client_metadata: None,
                responsesapi_client_metadata_patch: None,
                additional_context: None,
                expected_turn_id: active_turn.id.clone(),
            },
        })
        .await?;
    assert_eq!(steer.turn_id, active_turn.id);

    release.send(()).expect("the provider is waiting");
    let completed: TurnCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("turn/completed"),
    )
    .await??;
    assert_eq!(completed.turn.id, active_turn.id);
    assert_eq!(completed.turn.status, TurnStatus::Completed);

    let ThreadTurnsListResponse { data: turns, .. } = mcp
        .request(|request_id| ClientRequest::ThreadTurnsList {
            request_id,
            params: ThreadTurnsListParams {
                defer_images: false,
                thread_id: thread.id.clone(),
                cursor: None,
                limit: None,
                sort_direction: Some(SortDirection::Asc),
                items_view: Some(TurnItemsView::Full),
            },
        })
        .await?;
    assert_eq!(turns.len(), 1);
    let user_messages: Vec<(String, String)> = turns[0]
        .items
        .iter()
        .filter_map(|item| match &item.payload {
            ThreadItemPayload::UserMessage { content, .. } => {
                let text = content.iter().find_map(|part| match part {
                    UserInput::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })?;
                Some((item.id().to_string(), text))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        user_messages
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        vec!["Manage your own work", "Eliminate it then"]
    );
    let steer_item_id = user_messages[1].0.clone();

    // Empty beforeItemId is rejected without changing thread history.
    let bad_req = mcp
        .send_raw_request(
            "thread/revert",
            Some(serde_json::to_value(ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: active_turn.id.clone(),
                before_item_id: Some(String::new()),
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            })?),
        )
        .await?;
    let bad_err: JSONRPCError = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(bad_req)),
    )
    .await??;
    assert_eq!(bad_err.error.message, "beforeItemId must not be empty");

    // Mid-turn revert before the steered user message keeps the earlier portion of the turn.
    let ThreadRevertResponse {
        thread: reverted_thread,
        ..
    } = mcp
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: ThreadRevertParams {
                thread_id: thread.id.clone(),
                before_turn_id: active_turn.id.clone(),
                before_item_id: Some(steer_item_id),
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: None,
            },
        })
        .await?;
    let reverted: ThreadRevertedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/reverted"),
    )
    .await??;
    assert_eq!(reverted.thread_id, thread.id);
    assert_eq!(reverted_thread.id, thread.id);

    let ThreadTurnsListResponse {
        data: after_turns, ..
    } = mcp
        .request(|request_id| ClientRequest::ThreadTurnsList {
            request_id,
            params: ThreadTurnsListParams {
                defer_images: false,
                thread_id: thread.id.clone(),
                cursor: None,
                limit: None,
                sort_direction: Some(SortDirection::Asc),
                items_view: Some(TurnItemsView::Full),
            },
        })
        .await?;
    assert_eq!(after_turns.len(), 1);
    assert_eq!(after_turns[0].id, active_turn.id);
    assert_eq!(after_turns[0].status, TurnStatus::Interrupted);
    let remaining_users: Vec<String> = after_turns[0]
        .items
        .iter()
        .filter_map(|item| match &item.payload {
            ThreadItemPayload::UserMessage { content, .. } => {
                content.iter().find_map(|part| match part {
                    UserInput::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
            }
            _ => None,
        })
        .collect();
    assert_eq!(remaining_users, vec!["Manage your own work".to_string()]);

    // A subsequent turn must not send the reverted steer or its reply to the model.
    mcp.start_turn_and_wait_for_completion(TurnStartParams {
        thread_id: thread.id.clone(),
        input: vec![UserInput::Text {
            text: "Continue without steer".to_string(),
            text_elements: Vec::new(),
        }],
        ..Default::default()
    })
    .await?;

    let recorded = server.requests().await;
    assert_eq!(recorded.len(), 3);
    let steered_body = String::from_utf8_lossy(&recorded[1]);
    assert!(
        steered_body.contains("Eliminate it then"),
        "steer did not reach the model before rewind: {steered_body}"
    );
    let final_body = String::from_utf8_lossy(&recorded[2]);
    assert!(
        final_body.contains("Manage your own work"),
        "expected retained initial prompt in model context: {final_body}"
    );
    assert!(
        final_body.contains("Continue without steer"),
        "expected new prompt in model context: {final_body}"
    );
    assert!(
        !final_body.contains("Eliminate it then"),
        "reverted steer leaked into model context: {final_body}"
    );
    assert!(
        !final_body.contains("Steered reply"),
        "reverted reply leaked into model context: {final_body}"
    );
    server.shutdown().await;
    Ok(())
}

fn rewind_provider_reply(message: &str) -> Result<Vec<StreamingSseChunk>> {
    Ok(vec![StreamingSseChunk {
        gate: None,
        body: create_final_assistant_message_sse_response(message)?,
    }])
}

async fn turn_ids_from_cursor(
    mcp: &mut TestAppServer,
    thread_id: &str,
    cursor: Option<String>,
    sort_direction: Option<SortDirection>,
) -> Result<Vec<String>> {
    let ThreadTurnsListResponse { data, .. } = mcp
        .request(|request_id| ClientRequest::ThreadTurnsList {
            request_id,
            params: ThreadTurnsListParams {
                defer_images: false,
                thread_id: thread_id.to_string(),
                cursor,
                limit: None,
                sort_direction,
                items_view: None,
            },
        })
        .await?;
    Ok(data.into_iter().map(|turn| turn.id).collect())
}

async fn initialize_experimental(mcp: &mut TestAppServer) -> Result<()> {
    let initialized = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.initialize_with_capabilities(
            ClientInfo {
                name: "test-client".to_string(),
                title: None,
                version: "0.1.0".to_string(),
            },
            Some(InitializeCapabilities {
                required_human_approval: false,
                explicit_gateway_oauth: false,
                experimental_api: true,
                request_attestation: false,
                opt_out_notification_methods: None,
                mcp_server_openai_form_elicitation: false,
                extensions: None,
            }),
        ),
    )
    .await??;
    assert!(matches!(initialized, JSONRPCMessage::Response(_)));
    Ok(())
}

#[tokio::test]
async fn agent_fs_effects_are_live_and_retained_for_every_scope() -> Result<()> {
    use codex_app_server_protocol::PatchApplyStatus;
    use codex_app_server_protocol::ThreadChangesReadParams;
    use codex_app_server_protocol::ThreadChangesReadResponse;

    skip_if_remote!(Ok(()), "uses local paths outside the workspace");
    let workspace = TempDir::new()?;
    let external = tempfile::tempdir_in(std::env::current_dir()?)?;
    let paths = [
        workspace.path().canonicalize()?.join("empty.txt"),
        external.path().canonicalize()?.join("external.txt"),
    ];

    let provider = responses::start_mock_server().await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri())
        .enable_feature(Feature::CodeModeOnly)
        .with_sandbox_mode("danger-full-access")
        .write(codex_home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let workspace_path = workspace.path().canonicalize()?;
    let mut environment = app.auto_env_params()?;
    environment.cwd = AbsolutePathBuf::from_absolute_path(&workspace_path)?.into();
    let ThreadStartResponse { thread, .. } = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(workspace_path.display().to_string()),
                environments: Some(vec![environment]),
                history_mode: Some(ThreadHistoryMode::Paginated),
                ..Default::default()
            },
        })
        .await?;
    let scratch_dir = codex_protocol::shell_environment::session_tmp_path(
        ThreadId::from_string(&thread.id)?.into(),
    );
    let scratch = scratch_dir.join("scratch.txt");
    let paths_json = serde_json::to_string(&[&paths[0], &paths[1], &scratch])?;
    let source = format!(
        r#"const [workspace, external, scratch] = {paths_json};
           await fs.writeFile(workspace, "");
           await fs.writeFile(workspace, "");
           await fs.writeFile(external, "external\n");
           await fs.writeFile(scratch, "draft\n");
           await fs.writeFile(scratch, "final\n");"#
    );
    responses::mount_sse_sequence(
        &provider,
        vec![
            responses::sse(vec![
                responses::ev_custom_tool_call("edits", "exec", &source),
                responses::ev_completed("edits-complete"),
            ]),
            responses::sse_completed("done"),
        ],
    )
    .await;
    let _: TurnStartResponse = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: "Write files in all three scopes".into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            },
        })
        .await?;

    let mut live = Vec::new();
    let turn_id = loop {
        let message = timeout(DEFAULT_READ_TIMEOUT, app.read_next_message()).await??;
        let JSONRPCMessage::Notification(notification) = message else {
            continue;
        };
        match notification.method.as_str() {
            "item/completed" => {
                let event: ItemCompletedNotification =
                    serde_json::from_value(notification.params.expect("item params"))?;
                if matches!(&event.item.payload, ThreadItemPayload::FileChange { .. }) {
                    live.push(event.item.payload);
                }
            }
            "turn/completed" => {
                let event: TurnCompletedNotification =
                    serde_json::from_value(notification.params.expect("turn params"))?;
                break event.turn.id;
            }
            _ => {}
        }
    };
    let paths = [
        paths[0].display().to_string(),
        paths[1].display().to_string(),
        scratch.canonicalize()?.display().to_string(),
    ];
    assert_eq!(live.len(), 4);
    assert!(live.iter().all(|item| matches!(
        item,
        ThreadItemPayload::FileChange {
            status: PatchApplyStatus::Completed,
            ..
        }
    )));
    let history: ThreadItemsListResponse = app
        .request(|request_id| ClientRequest::ThreadItemsList {
            request_id,
            params: ThreadItemsListParams {
                defer_images: false,
                thread_id: thread.id.clone(),
                turn_id: Some(turn_id),
                cursor: None,
                limit: None,
                sort_direction: None,
                defer_output: None,
            },
        })
        .await?;
    assert_eq!(
        history
            .data
            .into_iter()
            .map(|entry| entry.item.payload)
            .filter(|item| matches!(item, ThreadItemPayload::FileChange { .. }))
            .collect::<Vec<_>>(),
        live,
    );

    let params = ThreadChangesReadParams {
        thread_id: thread.id.clone(),
        include_external: Some(true),
        include_ephemeral: Some(true),
        caller_thread_id: None,
        item_id: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: false,
        catalog_only: false,
        paths: None,
        limit: Some(100),
        cursor: None,
    };
    let receipts: ThreadChangesReadResponse = app
        .request(|request_id| ClientRequest::ThreadChangesRead {
            request_id,
            params: ThreadChangesReadParams {
                receipt_item_ids: Some(live.iter().map(|item| item.id().to_owned()).collect()),
                ..params.clone()
            },
        })
        .await?;
    let receipt_paths = live
        .iter()
        .map(|item| {
            let origin = receipts
                .changes
                .iter()
                .find(|origin| origin.item_id == item.id())
                .expect("receipt for the completed edit");
            receipts
                .files
                .iter()
                .find(|file| file.change_ids == std::slice::from_ref(&origin.change_id))
                .expect("receipt file")
                .absolute_path
                .as_str()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        receipt_paths,
        [
            paths[0].as_str(),
            paths[1].as_str(),
            paths[2].as_str(),
            paths[2].as_str()
        ]
    );

    let detail: ThreadChangesReadResponse = app
        .request(|request_id| ClientRequest::ThreadChangesRead {
            request_id,
            params: ThreadChangesReadParams {
                item_id: Some(live[3].id().to_owned()),
                ..params.clone()
            },
        })
        .await?;
    assert_eq!(detail.files.len(), 1);
    assert!(detail.files[0].unified_diff.contains("-draft\n+final\n"));

    let review: ThreadChangesReadResponse = app
        .request(|request_id| ClientRequest::ThreadChangesRead { request_id, params })
        .await?;
    assert_eq!(
        review
            .files
            .iter()
            .map(|file| (file.absolute_path.as_str(), file.scope.as_str()))
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            (paths[0].as_str(), "workspace"),
            (paths[1].as_str(), "external"),
            (paths[2].as_str(), "ephemeral"),
        ]),
    );
    assert_eq!(review.total_additions, 2);
    assert_eq!(review.callers.len(), 1);
    assert_eq!(review.callers[0].additions, 2);
    assert_eq!(review.callers[0].file_count, 3);
    Ok(())
}

#[tokio::test]
async fn thread_changes_updated_notifies_only_after_durable_edits() -> Result<()> {
    use codex_app_server_protocol::ThreadChangesUpdatedNotification;

    skip_if_remote!(Ok(()), "uses the local executor and Git worktree");
    let workspace = TempDir::new()?;
    let root = workspace.path();
    let init = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["init", "--quiet"])
        .current_dir(root)
        .output()?;
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    std::fs::write(root.join("README.md"), "hello\n")?;

    let provider = responses::start_mock_server().await;
    responses::mount_sse_sequence(
        &provider,
        vec![
            responses::sse(vec![
                responses::ev_custom_tool_call(
                    "ro",
                    "exec",
                    r#"const text = await fs.readFile("README.md", "utf8");
                       const out = await tools.exec_command({cmd: "pwd"});
                       if (!text.includes("hello") || out.exit_code !== 0) throw Error("unexpected");"#,
                ),
                responses::ev_completed("ro-complete"),
            ]),
            responses::sse_completed("ro-turn-done"),
            responses::sse(vec![
                responses::ev_custom_tool_call(
                    "edit",
                    "exec",
                    r#"await fs.writeFile("note.txt", "v1\n");
                       const out = await tools.exec_command({cmd: "printf 'shell\\n' > shell.txt"});
                       if (out.exit_code !== 0) throw Error("shell failed");"#,
                ),
                responses::ev_completed("edit-complete"),
            ]),
            responses::sse_completed("edit-turn-done"),
        ],
    )
    .await;

    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&provider.uri())
        .enable_feature(Feature::CodeModeOnly)
        .with_sandbox_mode("workspace-write")
        .write(codex_home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build()
        .await?;
    initialize_experimental(&mut app).await?;
    let started: ThreadStartResponse = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(root.display().to_string()),
                ..Default::default()
            },
        })
        .await?;
    let thread_id = started.thread.id;

    async fn collect_until_turn_completed(
        app: &mut TestAppServer,
    ) -> Result<(Vec<ThreadChangesUpdatedNotification>, String)> {
        let mut updates = Vec::new();
        loop {
            let message = timeout(DEFAULT_READ_TIMEOUT, app.read_next_message()).await??;
            let JSONRPCMessage::Notification(notification) = message else {
                continue;
            };
            if notification.method == "thread/changes/updated" {
                let update: ThreadChangesUpdatedNotification = serde_json::from_value(
                    notification.params.expect("thread/changes/updated params"),
                )?;
                updates.push(update);
            } else if notification.method == "turn/completed" {
                let done: TurnCompletedNotification =
                    serde_json::from_value(notification.params.expect("turn/completed params"))?;
                return Ok((updates, done.turn.id));
            }
        }
    }

    // Turn 1: read-only fs.readFile + pwd emits no thread/changes/updated notifications.
    app.clear_message_buffer();
    let _: TurnStartResponse = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread_id.clone(),
                input: vec![UserInput::Text {
                    text: "Read README and run pwd".into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            },
        })
        .await?;
    let (ro_updates, _) = collect_until_turn_completed(&mut app).await?;
    assert_eq!(ro_updates, Vec::new());

    // User shell pwd also emits no thread/changes/updated notifications.
    app.clear_message_buffer();
    let _: ThreadShellCommandResponse = app
        .request(|request_id| ClientRequest::ThreadShellCommand {
            request_id,
            params: ThreadShellCommandParams {
                thread_id: thread_id.clone(),
                command: "pwd".into(),
                timeout_ms: None,
            },
        })
        .await?;
    let (shell_updates, _) = collect_until_turn_completed(&mut app).await?;
    assert_eq!(shell_updates, Vec::new());

    // Turn 2: fs.writeFile + GitShell edit each emit thread/changes/updated.
    app.clear_message_buffer();
    let _: TurnStartResponse = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread_id.clone(),
                input: vec![UserInput::Text {
                    text: "Write note.txt and shell.txt".into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            },
        })
        .await?;
    let (edit_updates, edit_turn_id) = collect_until_turn_completed(&mut app).await?;
    let expected = ThreadChangesUpdatedNotification {
        root_thread_id: thread_id.clone(),
        thread_id: thread_id.clone(),
    };
    assert_eq!(edit_updates, vec![expected.clone(), expected.clone()]);

    // Reverting the edited turn with workspace undo also emits thread/changes/updated.
    let store =
        ChangeHistoryStore::open_existing(codex_protocol::shell_environment::change_history_path(
            codex_home.path(),
            ThreadId::from_string(&thread_id)?.into(),
        ))?;
    let ids: Vec<_> = store
        .list_entries()?
        .into_iter()
        .map(|entry| entry.id.to_string())
        .collect();
    assert_eq!(ids.len(), 2);
    app.clear_message_buffer();
    let _: ThreadRevertResponse = app
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: ThreadRevertParams {
                thread_id: thread_id.clone(),
                before_turn_id: edit_turn_id,
                before_item_id: None,
                expected_task_files: None,
                leave_task_files_alone: false,
                expected_change_ids: Some(ids),
            },
        })
        .await?;
    let mut saw_reverted = false;
    let mut saw_changes_updated = false;
    while !(saw_reverted && saw_changes_updated) {
        let message = timeout(DEFAULT_READ_TIMEOUT, app.read_next_message()).await??;
        let JSONRPCMessage::Notification(notification) = message else {
            continue;
        };
        if notification.method == "thread/reverted" {
            let reverted: ThreadRevertedNotification =
                serde_json::from_value(notification.params.expect("thread/reverted params"))?;
            assert_eq!(reverted.thread_id, thread_id);
            saw_reverted = true;
        } else if notification.method == "thread/changes/updated" {
            let updated: ThreadChangesUpdatedNotification = serde_json::from_value(
                notification.params.expect("thread/changes/updated params"),
            )?;
            assert_eq!(updated, expected);
            saw_changes_updated = true;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskRewindMode {
    Restore,
    PreserveExternal,
    Stable,
    Fork,
    Busy,
}

#[test_case::test_case(TaskRewindMode::Restore; "keep_workspace_and_restore_tasks")]
#[test_case::test_case(TaskRewindMode::PreserveExternal; "preserve_external_task_change")]
#[test_case::test_case(TaskRewindMode::Stable; "stable_rewind_keeps_task_files")]
#[test_case::test_case(TaskRewindMode::Fork; "fork_rewinds_own_workspace_edits_without_parent_tasks")]
#[test_case::test_case(TaskRewindMode::Busy; "terminal_blocks_task_preview_until_closed")]
#[tokio::test]
async fn task_ledger_edits_survive_failure_paging_and_restart(mode: TaskRewindMode) -> Result<()> {
    use codex_app_server_protocol::ThreadBackgroundTerminalsListParams;
    use codex_app_server_protocol::ThreadBackgroundTerminalsListResponse;
    use codex_app_server_protocol::ThreadBackgroundTerminalsTerminateParams;
    use codex_app_server_protocol::ThreadBackgroundTerminalsTerminateResponse;
    use codex_app_server_protocol::ThreadChangesReadParams;
    use codex_app_server_protocol::ThreadChangesReadResponse;

    skip_if_remote!(Ok(()), "uses local task files and agent shell");
    let workspace = TempDir::new()?;
    let root = workspace.path().canonicalize()?;
    assert!(
        std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status()?
            .success()
    );
    let state = TempDir::new()?;
    let state_dir = state.path().canonicalize()?;
    let tasks = state_dir.join("agent-work");
    #[cfg(unix)]
    {
        let target = state_dir.join("durable");
        std::fs::create_dir(&target)?;
        std::os::unix::fs::symlink(target, &tasks)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&tasks)?;
    let codex_home = TempDir::new()?;
    let provider = responses::start_mock_server().await;
    MockResponsesConfig::new(&provider.uri())
        .enable_feature(Feature::CodeModeOnly)
        .with_sandbox_mode("danger-full-access")
        .write(codex_home.path())?;
    let server = || {
        TestAppServer::builder()
            .with_codex_home(codex_home.path())
            .with_env_overrides(&[("XDG_STATE_HOME", state_dir.to_str())])
    };
    let mut app = server().build().await?;
    initialize_experimental(&mut app).await?;
    let mut environment = app.auto_env_params()?;
    environment.cwd = AbsolutePathBuf::from_absolute_path(&root)?.into();
    let ThreadStartResponse { thread, .. } = app
        .request(|request_id| ClientRequest::ThreadStart {
            request_id,
            params: ThreadStartParams {
                cwd: Some(root.display().to_string()),
                environments: Some(vec![environment]),
                history_mode: Some(ThreadHistoryMode::Paginated),
                ..Default::default()
            },
        })
        .await?;
    let file = tasks.join(format!("codex-{}-2.json", thread.id));
    let task = serde_json::json!({
        "title":"Prepare release",
        "cwd":root,
        "note":"Build first",
        "status":"active",
        "lines":[{"id":"one","outcome":"Make the build","source":"user","status":"active"}]
    });
    let mut settled = task.clone();
    settled["status"] = "done".into();
    settled["lines"][0]["status"] = "done".into();
    settled["lines"][0]["evidence"] = "built".into();
    let write = |data: &Value| {
        format!(
            "await fs.writeFile({}, JSON.stringify({data}));",
            serde_json::json!(file)
        )
    };
    let command = format!(
        r#"cd {} && printf 'built\n' >build.txt && n=2 && printf incomplete >{}/codex-{}-"$n".json; echo partial; exit 9"#,
        shlex::try_quote(&root.to_string_lossy())?,
        shlex::try_quote(&tasks.to_string_lossy())?,
        thread.id
    );
    let run = format!(
        "text(await tools.exec_command({{cmd:{}}}));",
        serde_json::json!(command)
    );
    let edit = |id: &str, code: &str| {
        responses::sse(vec![
            responses::ev_custom_tool_call(id, "exec", code),
            responses::ev_completed(id),
        ])
    };
    responses::mount_sse_sequence(
        &provider,
        vec![
            edit("begin", &write(&task)),
            edit("partial", &run),
            edit("settle", &write(&settled)),
            responses::sse_completed("done"),
        ],
    )
    .await;
    let _: TurnStartResponse = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: "Prepare release".into(),
                    text_elements: Vec::new(),
                }],
                ..Default::default()
            },
        })
        .await?;
    let mut ids = Vec::new();
    let mut failure = None;
    let turn_id = loop {
        let JSONRPCMessage::Notification(n) =
            timeout(DEFAULT_READ_TIMEOUT, app.read_next_message()).await??
        else {
            continue;
        };
        match n.method.as_str() {
            "item/completed" => {
                let event: ItemCompletedNotification =
                    serde_json::from_value(n.params.expect("item params"))?;
                match event.item.payload {
                    ThreadItemPayload::FileChange { id, .. } if id.starts_with("task-ledger:") => {
                        ids.push(id)
                    }
                    ThreadItemPayload::CommandExecution {
                        exit_code: Some(9),
                        aggregated_output,
                        ..
                    } => failure = aggregated_output,
                    _ => {}
                }
            }
            "turn/completed" => {
                let event: TurnCompletedNotification =
                    serde_json::from_value(n.params.expect("turn params"))?;
                assert_eq!(event.turn.status, TurnStatus::Completed);
                break event.turn.id;
            }
            _ => {}
        }
    };
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert!(failure.is_some_and(|out| out.contains("partial")));
    let read = ThreadChangesReadParams {
        thread_id: thread.id.clone(),
        include_external: Some(true),
        include_ephemeral: Some(true),
        caller_thread_id: None,
        item_id: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: false,
        catalog_only: false,
        paths: None,
        limit: Some(100),
        cursor: None,
    };
    let saved: ThreadChangesReadResponse = app
        .request(|request_id| ClientRequest::ThreadChangesRead {
            request_id,
            params: read.clone(),
        })
        .await?;
    assert_eq!(saved.file_count, 1);
    assert_eq!(saved.files[0].path, "build.txt");
    assert_eq!(saved.total_additions, 1);
    let workspace: ThreadRevertPreviewResponse = app
        .request(|request_id| ClientRequest::ThreadRevertPreview {
            request_id,
            params: ThreadRevertPreviewParams {
                thread_id: thread.id.clone(),
                before_turn_id: turn_id.clone(),
                before_item_id: None,
            },
        })
        .await?;
    assert_eq!(workspace.change_ids, saved.files[0].change_ids);
    let receipt_params = ThreadChangesReadParams {
        receipt_item_ids: Some(ids.clone()),
        ..read.clone()
    };
    let live: ThreadChangesReadResponse = app
        .request(|request_id| ClientRequest::ThreadChangesRead {
            request_id,
            params: receipt_params.clone(),
        })
        .await?;
    assert_eq!(live.files.len(), 3);
    for (id, kind) in ids.iter().zip(["Checklist", "Callout", "Checklist"]) {
        let receipt = live
            .changes
            .iter()
            .find(|origin| &origin.item_id == id)
            .expect("retained edit");
        let row = live
            .files
            .iter()
            .find(|f| f.change_ids == std::slice::from_ref(&receipt.change_id))
            .expect("receipt file");
        assert_eq!(row.absolute_path, file.canonicalize()?.to_string_lossy());
        let spec = row.ui_spec.as_ref().expect("inline task card");
        let elements = serde_json::to_value(&spec.elements)?;
        assert!(
            elements
                .as_object()
                .unwrap()
                .values()
                .any(|entry| entry["type"] == kind)
        );
        assert!(elements.to_string().contains("Prepare release"));
        if kind == "Callout" {
            assert!(elements.to_string().to_lowercase().contains("previous"));
            let detail: ThreadChangesReadResponse = app
                .request(|request_id| ClientRequest::ThreadChangesRead {
                    request_id,
                    params: ThreadChangesReadParams {
                        item_id: Some(id.clone()),
                        ..read.clone()
                    },
                })
                .await?;
            assert_eq!(detail.files[0].ui_spec.as_ref(), Some(spec));
            assert!(detail.files[0].unified_diff.contains("+incomplete"));
        }
    }
    app.shutdown_gracefully().await?;
    if mode == TaskRewindMode::PreserveExternal {
        std::fs::remove_file(&file)?;
    }
    let mut app = server().build().await?;
    let mut request = ThreadRevertParams {
        thread_id: thread.id.clone(),
        before_turn_id: turn_id.clone(),
        before_item_id: None,
        expected_change_ids: None,
        expected_task_files: None,
        leave_task_files_alone: false,
    };
    if mode == TaskRewindMode::Stable {
        let initialized = app
            .initialize_with_capabilities(
                ClientInfo {
                    name: "stable-rewind-test".into(),
                    title: None,
                    version: "0.1.0".into(),
                },
                Some(InitializeCapabilities::default()),
            )
            .await?;
        assert!(matches!(initialized, JSONRPCMessage::Response(_)));
        let _: ThreadResumeResponse = app
            .request(|request_id| ClientRequest::ThreadResume {
                request_id,
                params: ThreadResumeParams {
                    thread_id: thread.id.clone(),
                    ..Default::default()
                },
            })
            .await?;
        let exp_error = rewind_error(
            &mut app,
            &ThreadRevertParams {
                leave_task_files_alone: true,
                ..request.clone()
            },
        )
        .await?;
        assert!(exp_error.error.message.contains("leaveTaskFilesAlone"));
        let reverted: ThreadRevertResponse = app
            .request(|request_id| ClientRequest::ThreadRevert {
                request_id,
                params: request,
            })
            .await?;
        assert_eq!(reverted.thread.id, thread.id);
        assert!(
            turn_ids_from_cursor(
                &mut app,
                &thread.id,
                reverted.turns_backwards_cursor,
                /*sort_direction*/ None,
            )
            .await?
            .is_empty()
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&file)?)?,
            settled
        );
        assert_eq!(std::fs::read_to_string(root.join("build.txt"))?, "built\n");
        return Ok(());
    }
    initialize_experimental(&mut app).await?;
    let mut paged = Vec::new();
    let mut cursor = None;
    loop {
        let page: ThreadItemsListResponse = app
            .request(|request_id| ClientRequest::ThreadItemsList {
                request_id,
                params: ThreadItemsListParams {
                    thread_id: thread.id.clone(),
                    turn_id: Some(turn_id.clone()),
                    defer_images: false,
                    cursor,
                    sort_direction: Some(SortDirection::Asc),
                    defer_output: None,
                    limit: Some(1),
                },
            })
            .await?;
        for entry in page.data {
            if let ThreadItemPayload::FileChange { id, .. } = entry.item.payload
                && id.starts_with("task-ledger:")
            {
                paged.push(id);
            }
        }
        let Some(next) = page.next_cursor else {
            break;
        };
        cursor = Some(ThreadItemsListCursor::Opaque(next));
    }
    assert_eq!(paged, ids);
    for resume in [false, true] {
        if resume {
            let _: ThreadResumeResponse = app
                .request(|request_id| ClientRequest::ThreadResume {
                    request_id,
                    params: ThreadResumeParams {
                        thread_id: thread.id.clone(),
                        ..Default::default()
                    },
                })
                .await?;
        }
        let replay: ThreadChangesReadResponse = app
            .request(|request_id| ClientRequest::ThreadChangesRead {
                request_id,
                params: receipt_params.clone(),
            })
            .await?;
        assert_eq!(replay.files, live.files);
    }
    if mode == TaskRewindMode::Fork {
        let ThreadForkResponse { thread: fork, .. } = app
            .request(|request_id| ClientRequest::ThreadFork {
                request_id,
                params: ThreadForkParams {
                    thread_id: thread.id.clone(),
                    cwd: Some(root.display().to_string()),
                    ..Default::default()
                },
            })
            .await?;
        let fork_file = root.join("fork.txt");
        let fork_edit = format!(
            "await fs.writeFile({}, 'fork');",
            serde_json::json!(fork_file)
        );
        responses::mount_sse_sequence(
            &provider,
            vec![
                edit("fork-edit", &fork_edit),
                responses::sse_completed("fork-settled"),
            ],
        )
        .await;
        let completed = app
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: fork.id.clone(),
                input: vec![UserInput::Text {
                    text: "Edit fork workspace".into(),
                    text_elements: vec![],
                }],
                ..Default::default()
            })
            .await?;
        assert_eq!(completed.turn.status, TurnStatus::Completed);
        assert_eq!(std::fs::read_to_string(&fork_file)?, "fork");
        request.thread_id = fork.id.clone();
        let plan = task_rewind_preview(&mut app, &request).await?;
        assert_eq!(plan.task_files, None);
        assert_eq!(plan.task_reason, None);
        assert_eq!(plan.change_ids.len(), 1, "{plan:?}");
        request.expected_change_ids = Some(plan.change_ids);
        let _: ThreadRevertResponse = app
            .request(|request_id| ClientRequest::ThreadRevert {
                request_id,
                params: request,
            })
            .await?;
        assert!(!fork_file.exists());
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&file)?)?,
            settled
        );
        assert_eq!(std::fs::read_to_string(root.join("build.txt"))?, "built\n");
        return Ok(());
    }
    if mode == TaskRewindMode::Busy {
        let initial = task_rewind_preview(&mut app, &request)
            .await?
            .task_files
            .expect("idle task preview");
        responses::mount_sse_sequence(&provider, vec![
            edit("background", r#"text(await tools.exec_command({cmd:"read reply",tty:true,background:true}));"#),
            responses::sse_completed("terminal-started"),
        ]).await;
        let completed = app
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![UserInput::Text {
                    text: "Open terminal".into(),
                    text_elements: vec![],
                }],
                ..Default::default()
            })
            .await?;
        assert_eq!(completed.turn.status, TurnStatus::Completed);
        let terminals: ThreadBackgroundTerminalsListResponse = app
            .request(|request_id| ClientRequest::ThreadBackgroundTerminalsList {
                request_id,
                params: ThreadBackgroundTerminalsListParams {
                    thread_id: thread.id.clone(),
                    cursor: None,
                    limit: None,
                },
            })
            .await?;
        let [terminal] = terminals.data.as_slice() else {
            panic!("expected one live terminal: {terminals:?}");
        };
        let blocked = task_rewind_preview(&mut app, &request).await?;
        assert_eq!(blocked.task_files, None);
        assert_eq!(
            blocked.task_reason.as_deref(),
            Some("Task restoration is blocked: Wait for the thread and its delegates to be idle")
        );
        let error = rewind_error(
            &mut app,
            &ThreadRevertParams {
                expected_task_files: Some(initial),
                ..request.clone()
            },
        )
        .await?;
        assert!(
            error
                .error
                .message
                .contains("Wait for the thread and its delegates to be idle")
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&file)?)?,
            settled
        );
        let terminated: ThreadBackgroundTerminalsTerminateResponse = app
            .request(
                |request_id| ClientRequest::ThreadBackgroundTerminalsTerminate {
                    request_id,
                    params: ThreadBackgroundTerminalsTerminateParams {
                        thread_id: thread.id.clone(),
                        process_id: terminal.process_id.clone(),
                        invocation: None,
                    },
                },
            )
            .await?;
        assert!(terminated.terminated);
    }
    let preview = task_rewind_preview(&mut app, &request).await?;
    assert_eq!(preview.change_ids.len(), 1);
    if mode == TaskRewindMode::PreserveExternal {
        assert!(preview.task_reason.is_some());
        assert_eq!(preview.task_files, None);
        rewind_error(&mut app, &request).await?;
        request.leave_task_files_alone = true;
    } else {
        assert_eq!(preview.task_reason, None);
        let plan = preview
            .task_files
            .expect("must preview task restoration even when keeping workspace files");
        assert_eq!(plan.change_ids.len(), 3);
        assert_eq!(plan.delete, [format!("codex-{}-2.json", thread.id)]);
        assert!(plan.restore.is_empty());
        rewind_error(&mut app, &request).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&file)?)?,
            settled
        );
        request.expected_task_files = Some(plan);
    }
    let _: ThreadRevertResponse = app
        .request(|request_id| ClientRequest::ThreadRevert {
            request_id,
            params: request,
        })
        .await?;
    assert!(!file.exists());
    assert_eq!(std::fs::read_to_string(root.join("build.txt"))?, "built\n");
    Ok(())
}

async fn task_rewind_preview(
    app: &mut TestAppServer,
    target: &ThreadRevertParams,
) -> Result<ThreadRevertPreviewResponse> {
    app.request(|request_id| ClientRequest::ThreadRevertPreview {
        request_id,
        params: ThreadRevertPreviewParams {
            thread_id: target.thread_id.clone(),
            before_turn_id: target.before_turn_id.clone(),
            before_item_id: target.before_item_id.clone(),
        },
    })
    .await
}
