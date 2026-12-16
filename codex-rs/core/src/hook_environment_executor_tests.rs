use super::EnvironmentCommandExecutor;
use crate::config::PermissionProfileSnapshot;
use crate::environment_selection::TurnEnvironmentSnapshot;
use crate::environment_selection::TurnEnvironmentState;
use crate::hook_environment_executor::hook_workspace_roots;
use crate::session::tests::make_session_and_context;
use codex_hooks::HookEnvironmentExecutor;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_protocol::models::FileSystemPermissions;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_utils_path_uri::PathUri;
use std::sync::Mutex;
use test_case::test_case;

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

#[test_case("linux", vec!["/repo", "/repo-�", "/work"]; "posix executor")]
#[test_case("windows", vec![r"C:\repo", r"\\server\share\repo"]; "windows executor")]
#[test_case("unknown", vec![]; "unknown executor")]
#[tokio::test]
async fn hook_roots_match_executor_convention(os: &str, expected: Vec<&str>) {
    let (_session, turn) = make_session_and_context().await;
    let mut environment = turn
        .initial_environments
        .turn_environments()
        .next()
        .expect("local environment")
        .clone();
    environment.executor_platform_os = Some(os.to_string());
    environment.selection.workspace_roots =
        vec![PathUri::parse("file:///requested-only").expect("requested root")];
    environment.config_mut().workspace_roots = [
        "file:///repo",
        "file:///C:/repo",
        "file://server/share/repo",
        "file:///repo-%FF",
        "file:///repo-%EF%BF%BD",
        "file:///w%6Frk",
    ]
    .into_iter()
    .map(|uri| PathUri::parse(uri).expect("workspace root"))
    .collect();
    environment.config_mut().permission_profile =
        PermissionProfileSnapshot::legacy(PermissionProfile::Disabled);
    assert_eq!(hook_workspace_roots(&turn, &environment), expected);
}

#[tokio::test]
async fn hook_roots_include_only_paths_readable_with_the_owners_grant() {
    let (_session, turn) = make_session_and_context().await;
    let mut owner = turn
        .initial_environments
        .local()
        .expect("local owner")
        .clone();
    owner.executor_platform_os = Some("linux".to_string());
    let repo = PathUri::parse("file:///repo").expect("repo root");
    owner.selection.cwd = PathUri::parse("file:///").expect("cwd");
    owner.config_mut().workspace_roots = vec![
        repo.clone(),
        PathUri::parse("file:///other").expect("other root"),
    ];
    owner.config_mut().permission_profile =
        PermissionProfileSnapshot::legacy(PermissionProfile::default());
    assert!(hook_workspace_roots(&turn, &owner).is_empty());

    let grant = AdditionalPermissionProfile {
        file_system: Some(FileSystemPermissions {
            entries: vec![FileSystemSandboxEntry::new(
                repo.into(),
                FileSystemAccessMode::Read,
            )],
            glob_scan_max_depth: None,
        }),
        ..Default::default()
    };
    turn.record_granted_permissions(
        "other-owner",
        grant.clone(),
        /*strict_auto_review*/ false,
    );
    assert!(hook_workspace_roots(&turn, &owner).is_empty());
    turn.record_granted_permissions(
        &owner.selection.environment_id,
        grant,
        /*strict_auto_review*/ false,
    );
    assert_eq!(hook_workspace_roots(&turn, &owner), ["/repo"]);
}

#[test_case(false; "turn grants")]
#[test_case(true; "session grants")]
#[tokio::test]
async fn hook_roots_use_owner_grants_and_cache_only_within_event(session_grant: bool) {
    let (session, turn) = make_session_and_context().await;
    let session = Arc::new(session);
    let turn = Arc::new(turn);
    let mut owner = turn
        .initial_environments
        .local()
        .expect("local owner")
        .clone();
    owner.executor_platform_os = Some("linux".to_string());
    let root = PathUri::parse("file:///repo").expect("root");
    owner.selection.cwd = root.clone();
    owner.config_mut().workspace_roots = vec![root.clone()];
    owner.config_mut().permission_profile =
        PermissionProfileSnapshot::legacy(PermissionProfile::read_only());
    let owner_id = owner.selection.environment_id.clone();
    let grant = AdditionalPermissionProfile {
        file_system: Some(FileSystemPermissions {
            entries: vec![FileSystemSandboxEntry::new(
                root.clone().into(),
                FileSystemAccessMode::Write,
            )],
            glob_scan_max_depth: None,
        }),
        ..Default::default()
    };
    turn.record_granted_permissions(&owner_id, grant.clone(), /*strict_auto_review*/ false);
    let event = EnvironmentCommandExecutor {
        environments: TurnEnvironmentSnapshot {
            environments: vec![TurnEnvironmentState::Ready(owner.clone())],
        },
        turn: Arc::clone(&turn),
        workspace_roots: Mutex::default(),
    };
    assert!(event.workspace_roots.lock().expect("cache").is_empty());
    let roots = event.workspace_roots(/*environment_id*/ None);
    assert_eq!(roots.as_ref(), ["/repo"]);
    assert!(Arc::ptr_eq(&roots, &event.workspace_roots(Some(&owner_id))));
    assert_eq!(event.workspace_roots.lock().expect("cache").len(), 1);
    let mut denied_grant = grant;
    denied_grant
        .file_system
        .as_mut()
        .expect("filesystem grant")
        .entries
        .push(FileSystemSandboxEntry::new(
            root.join("private").expect("denied child").into(),
            FileSystemAccessMode::Deny,
        ));
    turn.record_granted_permissions(
        "other-owner",
        denied_grant.clone(),
        /*strict_auto_review*/ false,
    );
    assert_eq!(hook_workspace_roots(&turn, &owner), ["/repo"]);
    if session_grant {
        session
            .services
            .record_granted_permissions(&owner_id, denied_grant);
    } else {
        turn.record_granted_permissions(&owner_id, denied_grant, /*strict_auto_review*/ false);
    }
    let next_event = EnvironmentCommandExecutor {
        workspace_roots: Mutex::default(),
        ..event
    };
    let empty = next_event.workspace_roots(/*environment_id*/ None);
    assert!(empty.is_empty());
    assert!(Arc::ptr_eq(
        &empty,
        &next_event.workspace_roots(Some(&owner_id))
    ));
    let next_turn = session
        .new_turn_with_default_settings("next-turn".to_string(), Default::default())
        .await;
    assert_eq!(
        hook_workspace_roots(&next_turn, &owner).is_empty(),
        session_grant
    );
    for profile in [
        PermissionProfile::Disabled,
        PermissionProfile::External {
            network: Default::default(),
        },
    ] {
        owner.config_mut().permission_profile = PermissionProfileSnapshot::legacy(profile);
        assert_eq!(hook_workspace_roots(&turn, &owner), ["/repo"]);
    }
}
