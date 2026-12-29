//! Inspect what the next model request actually sees across exec calls.

use super::*;
use core_test_support::TempDirExt;
use core_test_support::test_codex::local_requests;
use pretty_assertions::assert_eq;

async fn exec_turn(
    server: &MockServer,
    test: &TestCodex,
    id: &str,
    source: &str,
) -> Result<String> {
    responses::mount_sse_once(
        server,
        sse(vec![
            ev_response_created(id),
            ev_custom_tool_call(id, "exec", source),
            ev_completed(id),
        ]),
    )
    .await;
    let follow_up = responses::mount_sse_once(
        server,
        sse(vec![
            ev_assistant_message(&format!("answer-{id}"), "done"),
            ev_completed(&format!("done-{id}")),
        ]),
    )
    .await;
    test.submit_turn(id).await?;
    let items = custom_tool_output_items(&follow_up.single_request(), id);
    Ok(items
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect())
}

fn recovery_pragma(output: &str) -> &str {
    assert!(output.contains("Script failed\n"), "{output}");
    assert_eq!(output.matches("Recover: ").count(), 1, "{output}");
    output
        .split_once("Recover: ")
        .unwrap()
        .1
        .split_once(" then ")
        .unwrap()
        .0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patch_revisions_and_duplicates_execute_effects_only_once() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let source = format!(
        r#"// @exec: {{"max_output_tokens": 256}}
// {}
const value = ;
store("runs", (load("runs") ?? 0) + 1);
text(value * 2);"#,
        "x".repeat(1_500)
    );
    let failure = exec_turn(&server, &test, "syntax", &source).await?;
    assert!(
        failure.contains("SyntaxError") && failure.contains("line 2,"),
        "{failure}"
    );
    let first = recovery_pragma(&failure);
    let mismatch = format!("{first}\n@@ 2\n-const value = 0;\n+const value = 21;");
    let rejected = exec_turn(&server, &test, "mismatch", &mismatch).await?;
    assert!(rejected.contains("mismatch"), "{rejected}");
    let update = format!("{first}\n@@ 2\n-const value = ;\n+const value = missing;");
    let failed_again = exec_turn(&server, &test, "reference", &update).await?;
    assert!(failed_again.contains("ReferenceError"), "{failed_again}");
    let second = recovery_pragma(&failed_again);
    assert_ne!(first, second);
    let fix = format!("{second}\n@@\n-const value = missing;\n+const value = 21;");
    let output = exec_turn(&server, &test, "corrected", &fix).await?;
    assert!(
        output.contains("Script completed") && output.ends_with("42"),
        "{output}"
    );
    let duplicate = exec_turn(&server, &test, "duplicate", &fix).await?;
    assert!(duplicate.contains("cell ID"), "{duplicate}");
    let other = exec_turn(&server, &test, "different", &fix.replace("21", "22")).await?;
    assert!(other.contains("consumed"), "{other}");
    let count = exec_turn(&server, &test, "count", "text(load('runs'))").await?;
    assert!(count.ends_with("Output:\n1"), "{count}");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[test_case::test_case(&[]; "host_budget")]
#[test_case::test_case(&[Feature::CodeModeHostOutputTruncation]; "client_budget")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tiny_output_budget_preserves_a_usable_hint(disabled: &'static [Feature]) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(disabled).build(&server).await?;
    let source = format!(
        "// @exec: {{\"max_output_tokens\": 5}}\n// {}\nconst n = ;\ntext(n);",
        "x".repeat(1_500)
    );
    let failure = exec_turn(&server, &test, "tiny", &source).await?;
    assert!(failure.contains("truncated"), "{failure}");
    let pragma = recovery_pragma(&failure);
    let repair = format!("{pragma}\n@@ 2\n-const n = ;\n+const n = 42;");
    let output = exec_turn(&server, &test, "tiny-repair", &repair).await?;
    assert!(output.ends_with("Output:\n42"), "{output}");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_settings_cannot_retarget_a_repair_to_another_workspace() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let next = tempfile::tempdir()?;
    let source = format!(
        "// {}\nconst n = ;\nawait fs.writeFile('result', String(n));",
        "x".repeat(1_500)
    );
    let failure = exec_turn(&server, &test, "first-workspace", &source).await?;
    let edit = format!(
        "{}\n@@ 2\n-const n = ;\n+const n = 1;",
        recovery_pragma(&failure)
    );
    core_test_support::submit_thread_settings(
        &test.codex,
        ThreadSettingsOverrides {
            environments: Some(local_requests(next.abs())),
            ..Default::default()
        },
    )
    .await?;
    let output = exec_turn(&server, &test, "different-workspace", &edit).await?;
    assert!(!next.path().join("result").exists(), "{output}");
    assert!(!test.cwd_path().join("result").exists(), "{output}");
    assert!(output.contains("expired recovery target"), "{output}");

    // This workspace can still run its own code, including the same relative write.
    let fresh = source.replace("const n = ;", "const n = 2;");
    let output = exec_turn(&server, &test, "fresh", &fresh).await?;
    assert!(output.contains("Script completed"), "{output}");
    assert_eq!(std::fs::read_to_string(next.path().join("result"))?, "2");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_successfully_repaired_cd_moves_and_expires_other_targets() -> Result<()> {
    skip_if_no_network!(Ok(()));
    core_test_support::skip_if_remote!(Ok(()), "cd requires a local workspace");
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let next = test.cwd_path().join("next");
    std::fs::create_dir(&next)?;
    let source = format!("// {}\ncd('next');\nmissing();", "x".repeat(1_500));
    let failure = exec_turn(&server, &test, "move", &source).await?;
    let repair = format!(
        "{}\n@@ 3\n-missing();\n+text(42);",
        recovery_pragma(&failure)
    );

    // A failed cd keeps the old workspace and its targets. Only the
    // successful edit can move us, and it must not move us a second time.
    let other = exec_turn(&server, &test, "other", &source).await?;
    let second = format!("{}\n@@ 3\n-missing();\n+text(43);", recovery_pragma(&other));
    let output = exec_turn(&server, &test, "repair", &repair).await?;
    assert!(
        output.ends_with(&format!("cwd: {}", next.canonicalize()?.display())),
        "{output}"
    );
    let output = exec_turn(&server, &test, "return", "cd('..')").await?;
    assert!(
        output.ends_with(&format!(
            "cwd: {}",
            test.cwd_path().canonicalize()?.display()
        )),
        "{output}"
    );

    // Even returning to the exact previous path cannot resurrect an old ID.
    let output = exec_turn(&server, &test, "stale", &second).await?;
    assert!(output.contains("expired recovery target"), "{output}");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_reset_expires_recovery_targets() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let source = format!("// {}\nconst n = ;\ntext(n);", "x".repeat(1_500));
    let failure = exec_turn(&server, &test, "before-reset", &source).await?;
    let pragma = recovery_pragma(&failure);
    test.codex.submit(Op::Compact { reload: None }).await?;
    wait_for_event(&test.codex, |event| {
        assert!(!matches!(event, EventMsg::Error(_)), "{event:?}");
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    let edit = format!("{pragma}\n@@ 2\n-const n = ;\n+const n = 1;");
    let output = exec_turn(&server, &test, "after-reset", &edit).await?;
    assert!(output.contains("expired recovery target"), "{output}");
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn short_failures_and_failures_after_effects_do_not_offer_recovery() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let test = code_mode_test_builder(&[]).build(&server).await?;
    let pad = "x".repeat(1_500);
    for (id, source) in [
        ("short", "const bad = ;".to_string()),
        ("store", format!("// {pad}\nstore('x',1); missing()")),
        (
            "shell",
            format!("// {pad}\nawait tools.exec_command({{cmd:'echo done'}}); missing()"),
        ),
        (
            "write",
            format!("// {pad}\nawait fs.writeFile('example','x'); missing()"),
        ),
    ] {
        let output = exec_turn(&server, &test, id, &source).await?;
        assert!(output.contains("Script failed\n"), "{output}");
        assert!(!output.contains("Recover:"), "{output}");
    }
    test.codex.shutdown_and_wait().await?;
    Ok(())
}
