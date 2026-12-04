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
        .preview("void 0".into(), &mut Draft::default())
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
            self.0.take().expect("single callback").send(()).unwrap();
            let release = self.1.take().unwrap();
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
        let mut revision = provider.preview("await fs.readFile('held','utf8')".into(), &mut fs);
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
            release.send(()).unwrap();
            assert!(revision.await.is_err());
        } else {
            drop(revision);
        }
    }

    let mut draft = Draft::default();
    provider
        .preview("await fs.writeFile('p','v')".into(), &mut draft)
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
