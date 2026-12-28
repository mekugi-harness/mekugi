use codex_code_mode::CodeModePreviewFs;
use codex_code_mode::CodeModeSessionResultFuture;
use codex_core::ProcessOwnedGrpcCodeModeSessionProvider;
use pretty_assertions::assert_eq;
use serde_json::Value;

use super::*;

#[derive(Default)]
struct Draft {
    calls: Vec<Value>,
}

impl CodeModePreviewFs for Draft {
    fn apply<'a>(&'a mut self, op: Value) -> CodeModeSessionResultFuture<'a, Option<Value>> {
        self.calls.push(op.clone());
        Box::pin(async move {
            Ok(match op["op"].as_str() {
                Some("readFile") => Some(json!({"value":"mode=off"})),
                Some("writeFile") => Some(json!({})),
                _ => None,
            })
        })
    }
}

#[tokio::test]
async fn preview_uses_ordered_private_callbacks_before_any_session_opens() -> Result<()> {
    let host = HostHarness::start("grpc://127.0.0.1:0").await?;
    let remote = GrpcCodeModeSessionProvider::new(host.endpoint.clone());
    let local = ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(
        codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?,
    );
    for provider in [&remote as &dyn CodeModeSessionProvider, &local] {
        let mut draft = Draft::default();
        provider
            .preview(
                r#"
            const baseline = await fs.readFile("test.ini", "utf8");
            await fs.writeFile("test.ini", baseline.replace(/off$/, "manual"));
            try {
                await fs.chmod("test.ini", "777");
            } finally {
                await fs.rm("unreached");
            }
        "#
                .to_string(),
                None,
                &mut draft,
            )
            .await
            .map_err(anyhow::Error::msg)?;
        assert_eq!(
            draft.calls,
            vec![
                json!({"op":"readFile", "path":"test.ini"}),
                json!({"op":"writeFile", "path":"test.ini", "data":"mode=manual", "flag":"w"}),
                json!({"op":"chmod", "path":"test.ini", "mode":511}),
            ]
        );
    }
    Ok(())
}

#[tokio::test]
async fn stored_snapshot_replay_is_read_only_and_session_scoped() -> Result<()> {
    let host = HostHarness::start("grpc://127.0.0.1:0").await?;
    let provider = GrpcCodeModeSessionProvider::new(host.endpoint.clone());
    let first = provider
        .create_session()
        .await
        .map_err(anyhow::Error::msg)?;
    let second = provider
        .create_session()
        .await
        .map_err(anyhow::Error::msg)?;
    let delegate = Arc::new(NoopCodeModeSessionDelegate);
    let seed = execute(
        &first,
        request(
            r#"
            store("object", {name: "first"});
            store("nil", null);
            let deep = "leaf";
            for (let i = 0; i < 127; i++) deep = [deep];
            store("deep", deep);
        "#,
        ),
        delegate.clone(),
    )
    .await?;
    assert!(
        matches!(
            seed,
            RuntimeResponse::Result {
                error_text: None,
                ..
            }
        ),
        "{seed:?}"
    );

    let captured = first
        .stored_values_snapshot()
        .await
        .map_err(anyhow::Error::msg)?;
    let empty = second
        .stored_values_snapshot()
        .await
        .map_err(anyhow::Error::msg)?;
    assert_eq!(captured.revision, 1);
    assert_eq!(empty.revision, 0);
    let source = r#"
        const obj = load("object");
        if (obj) obj.name = "changed";
        if (load("nil") === null && load("missing") === undefined) {
            let leaf = load("deep");
            for (let i = 0; i < 127; i++) leaf = leaf[0];
            await fs.writeFile("first", load("object").name + ":" + leaf);
        } else if (load("object") === undefined) {
            await fs.writeFile("second", "empty");
        }
        store("object", {});
        await fs.writeFile("not-reached", "wrong");
    "#;
    for (snapshot, path, data) in [
        (captured.clone(), "first", "first:leaf"),
        (empty, "second", "empty"),
    ] {
        let mut draft = Draft::default();
        provider
            .preview(source.into(), Some(snapshot), &mut draft)
            .await
            .map_err(anyhow::Error::msg)?;
        assert_eq!(
            draft.calls,
            vec![json!({"op":"writeFile", "path":path, "data":data, "flag":"w"})]
        );
    }
    assert_eq!(
        first
            .stored_values_snapshot()
            .await
            .map_err(anyhow::Error::msg)?,
        captured
    );

    let bytes = codex_code_mode::host::MAX_PREVIEW_FRAME_BYTES;
    let source = format!(r#"store("large", "x".repeat({bytes}));"#);
    let oversized = execute(&first, request(&source), delegate).await?;
    assert!(
        matches!(
            oversized,
            RuntimeResponse::Result {
                error_text: None,
                ..
            }
        ),
        "{oversized:?}"
    );
    assert!(first.stored_values_snapshot().await.is_err());
    let mut draft = Draft::default();
    provider.preview(
        r#"await fs.writeFile("reached", "ok"); if (load("object") === undefined) await fs.writeFile("wrong", "bad");"#.into(),
        None,
        &mut draft,
    ).await.map_err(anyhow::Error::msg)?;
    assert_eq!(
        draft.calls,
        vec![json!({"op":"writeFile", "path":"reached", "data":"ok", "flag":"w"})]
    );
    first.shutdown().await.map_err(anyhow::Error::msg)?;
    assert!(first.stored_values_snapshot().await.is_err());
    second.shutdown().await.map_err(anyhow::Error::msg)?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn preview_reuses_its_worker_and_recovers_independently_of_live_cells() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut remote = HostHarness::start("grpc://127.0.0.1:0").await?;
    let provider = GrpcCodeModeSessionProvider::new(remote.endpoint.clone());
    let pid = remote._child.id().context("remote host id")?;
    let children = std::path::PathBuf::from(format!("/proc/{pid}/task/{pid}/children"));
    let remote_worker = exercise_worker_lifetime(&provider, &children).await?;
    remote._child.kill().await?;
    wait_for_reap(remote_worker).await?;

    let directory = tempfile::TempDir::new()?;
    let program = directory.path().join("host");
    std::os::unix::fs::symlink(
        codex_utils_cargo_bin::cargo_bin("codex-code-mode-host")?,
        directory.path().join("runtime"),
    )?;
    std::fs::write(
        &program,
        r#"#!/bin/sh
if [ "$1" = "--preview-worker" ]; then printf '%s\n' "$$" > "${0%/*}/pid"; fi
exec "${0%/*}/runtime" "$@"
"#,
    )?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
    let provider = ProcessOwnedGrpcCodeModeSessionProvider::with_host_program(program);
    // Preview must not launch the normal cell host.
    provider
        .preview("void 0".into(), None, &mut Draft::default())
        .await
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        provider
            .sample_process_metrics()
            .await
            .map_err(anyhow::Error::msg)?,
        codex_code_mode::CodeModeProcessMetricsSample::NotRunning
    );
    let local_worker = exercise_worker_lifetime(&provider, &directory.path().join("pid")).await?;
    drop(provider);
    wait_for_reap(local_worker).await?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn wait_for_reap(pid: u32) -> Result<()> {
    let process = format!("/proc/{pid}");
    while tokio::fs::try_exists(&process).await? {
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
async fn exercise_worker_lifetime(
    provider: &dyn CodeModeSessionProvider,
    worker_pid_file: &std::path::Path,
) -> Result<u32> {
    struct Paused(
        Option<tokio::sync::oneshot::Sender<()>>,
        Option<tokio::sync::oneshot::Receiver<()>>,
    );
    impl CodeModePreviewFs for Paused {
        fn apply<'a>(&'a mut self, _: Value) -> CodeModeSessionResultFuture<'a, Option<Value>> {
            let (Some(signal), Some(release)) = (self.0.take(), self.1.take()) else {
                return Box::pin(async { Err("single callback".to_string()) });
            };
            if signal.send(()).is_err() {
                return Box::pin(async { Err("signal receiver dropped".to_string()) });
            }
            Box::pin(async move {
                release.await.map_err(|err| err.to_string())?;
                Ok(Some(json!({})))
            })
        }
    }

    let session = provider
        .create_session()
        .await
        .map_err(anyhow::Error::msg)?;
    let delegate = Arc::new(NoopCodeModeSessionDelegate);
    execute(&session, request("store('kept',42)"), delegate.clone()).await?;
    let worker_id = || -> Result<u32> {
        std::fs::read_to_string(worker_pid_file)?
            .trim()
            .parse()
            .context("one active preview worker")
    };

    let mut first = None;
    // Cancel more blocked revisions than the worker has slots. They must
    // release their isolates while the process and the live cell store survive.
    for round in 0..6 {
        let (signal, reached) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let mut fs = Paused(Some(signal), Some(wait));
        let mut revision =
            provider.preview("await fs.readFile('held','utf8')".into(), None, &mut fs);
        tokio::select! {
            r = &mut revision => anyhow::bail!("unexpected completion {r:?}"),
            r = reached => r?,
        }
        let worker = worker_id()?;
        assert_eq!(*first.get_or_insert(worker), worker);
        if round == 5 {
            let status = std::process::Command::new("kill")
                .args(["-KILL", &worker.to_string()])
                .status()?;
            anyhow::ensure!(status.success(), "could not terminate worker");
            release
                .send(())
                .map_err(|()| anyhow::anyhow!("release receiver dropped"))?;
            assert!(revision.await.is_err());
        } else {
            drop(revision);
        }
    }

    let mut draft = Draft::default();
    provider
        .preview("await fs.writeFile('p','v')".into(), None, &mut draft)
        .await
        .map_err(anyhow::Error::msg)?;
    assert_eq!(
        draft.calls,
        vec![json!({"op":"writeFile","path":"p","data":"v","flag":"w"})]
    );
    let replacement = worker_id()?;
    assert_ne!(Some(replacement), first);
    let response = execute(&session, request("text(load('kept'))"), delegate).await?;
    let RuntimeResponse::Result {
        error_text,
        content_items,
        ..
    } = response
    else {
        anyhow::bail!("expected execution result");
    };
    assert_eq!(error_text, None);
    assert_eq!(
        content_items,
        vec![FunctionCallOutputContentItem::InputText { text: "42".into() }]
    );
    session.shutdown().await.map_err(anyhow::Error::msg)?;
    Ok(replacement)
}
