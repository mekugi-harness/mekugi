use std::sync::Arc;
use std::time::Duration;

use codex_exec_server::ExecProcess;
use codex_exec_server::ExecProcessEventReceiver;
use codex_exec_server::ExecProcessFuture;
use codex_exec_server::ProcessId;
use codex_exec_server::ProcessSignal;
use codex_exec_server::ReadResponse;
use codex_exec_server::WriteResponse;
use codex_exec_server::WriteStatus;
use pretty_assertions::assert_eq;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::time::Instant;

use super::complete_hook;
use super::hook_input;

struct HookProcess {
    writes: mpsc::UnboundedSender<Vec<u8>>,
    status: Option<WriteStatus>,
    terminated: Notify,
}

impl ExecProcess for HookProcess {
    fn process_id(&self) -> &ProcessId {
        unreachable!()
    }

    fn subscribe_wake(&self) -> watch::Receiver<u64> {
        unreachable!()
    }

    fn subscribe_events(&self) -> ExecProcessEventReceiver {
        ExecProcessEventReceiver::empty()
    }

    fn read(
        &self,
        _: Option<u64>,
        _: Option<usize>,
        _: Option<u64>,
    ) -> ExecProcessFuture<'_, ReadResponse> {
        assert_eq!(self.status, Some(WriteStatus::Accepted));
        Box::pin(async {
            Ok(ReadResponse {
                chunks: Vec::new(),
                next_seq: 1,
                exited: true,
                exit_code: Some(0),
                closed: true,
                failure: None,
                sandbox_denied: false,
            })
        })
    }

    fn write(&self, chunk: Vec<u8>) -> ExecProcessFuture<'_, WriteResponse> {
        Box::pin(async move {
            self.writes.send(chunk).expect("record hook input");
            match self.status {
                Some(status) => Ok(WriteResponse { status }),
                None => std::future::pending().await,
            }
        })
    }

    fn signal(&self, _: ProcessSignal) -> ExecProcessFuture<'_, ()> {
        unreachable!()
    }

    fn terminate(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(async {
            self.terminated.notify_one();
            Ok(())
        })
    }
}

#[tokio::test]
async fn environment_hook_input_writes() -> anyhow::Result<()> {
    for (mib, expected_writes) in [(8, 1), (11, 2)] {
        let prompt = "🦀".repeat(mib * 1024 * 1024 / "🦀".len());
        let json = format!(r#"{{"prompt":"{prompt}"}}"#);
        let (writes, mut chunks) = mpsc::unbounded_channel();
        let process = Arc::new(HookProcess {
            writes,
            status: Some(WriteStatus::Accepted),
            terminated: Notify::new(),
        });
        let result = complete_hook(
            process,
            hook_input(&json),
            Instant::now() + Duration::from_secs(5),
        )
        .await?;
        assert_eq!(result.exit_code, 0);
        assert_eq!(chunks.len(), expected_writes);
        let mut received = Vec::new();
        while let Ok(chunk) = chunks.try_recv() {
            assert!(chunk.len() <= 10 * 1024 * 1024);
            received.extend(chunk);
        }
        assert!(received == format!("{json}\n").as_bytes());
    }
    Ok(())
}

#[tokio::test]
async fn environment_hook_rejection_or_cancellation_stops_writes_and_terminates()
-> anyhow::Result<()> {
    for status in [Some(WriteStatus::StdinClosed), None] {
        let (writes, mut chunks) = mpsc::unbounded_channel();
        let process = Arc::new(HookProcess {
            writes,
            status,
            terminated: Notify::new(),
        });
        let mut completion = Box::pin(complete_hook(
            process.clone(),
            vec![b'x'; 11 * 1024 * 1024],
            Instant::now() + Duration::from_secs(5),
        ));
        if status.is_some() {
            let error = completion.await.err().expect("rejected hook input");
            assert!(error.to_string().contains("StdinClosed"));
        } else {
            assert!(futures::poll!(&mut completion).is_pending());
            drop(completion);
        }
        tokio::time::timeout(Duration::from_secs(5), process.terminated.notified()).await?;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks.try_recv()?.len(), 10 * 1024 * 1024);
    }
    Ok(())
}
