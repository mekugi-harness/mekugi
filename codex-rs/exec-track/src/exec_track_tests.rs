use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
use codex_change_history::FileSnapshot;
use codex_change_history::{
    ChangeAuthor, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeScope, ChangeSourceKind,
    CoverageStatus,
};
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::WriteObserverSession;
use crate::ipc::{handle_framed_message, serve_unix_message};
use crate::persist::ObservationState;
use crate::persist::PathOperation;

struct TrackFixture {
    _root: TempDir,
    ws: PathBuf,
    store: PathBuf,
    obs_dir: PathBuf,
}

impl TrackFixture {
    fn new() -> Self {
        let root = TempDir::new().expect("root");
        let ws = root.path().join("ws");
        let store = root.path().join("store");
        let obs_dir = root.path().join("obs");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&obs_dir).unwrap();
        Self {
            _root: root,
            ws,
            store,
            obs_dir,
        }
    }

    fn persist(&self, obs: WriteObserverSession, thread_id: &str, call_id: &str) -> ChangeRecord {
        obs.finish_and_persist(
            &self.store,
            &self.ws,
            None,
            sample_metadata(thread_id, call_id, self.ws.clone()),
        )
        .expect("persist")
        .expect("record")
    }

    fn state(&self, call_id: &str) -> ObservationState {
        ObservationState::new_with_workspace(
            call_id.to_string(),
            self.obs_dir.clone(),
            Some(self.ws.clone()),
            Arc::new(|_| true),
        )
    }
}

fn sample_metadata(thread_id: &str, call_id: &str, workspace_root: PathBuf) -> ChangeMetadata {
    ChangeMetadata {
        author: Some(ChangeAuthor::from_thread_id(thread_id)),
        thread_id: thread_id.to_string(),
        session_id: "sess-1".to_string(),
        turn_id: "turn-1".to_string(),
        call_id: call_id.to_string(),
        source_kind: if thread_id.is_empty() {
            ChangeSourceKind::UserShell
        } else {
            ChangeSourceKind::ShellWrite
        },
        workspace_root,
        created_at: 1_700_000_000,
        exit_code: Some(0),
        summary: Some("test".to_string()),
        claim_key: None,
    }
}

fn start_obs(call_id: &str) -> WriteObserverSession {
    WriteObserverSession::start(call_id.to_string(), |_| true).expect("obs")
}

fn record_and_write(obs: &WriteObserverSession, path: &Path, data: &[u8]) {
    obs.state.lock().unwrap().record_pre_write(path);
    fs::write(path, data).unwrap();
}

#[test]
fn concurrent_agents_same_worktree_different_files_stay_isolated() {
    let f = TrackFixture::new();
    let (file_a, file_b) = (f.ws.join("a.txt"), f.ws.join("b.txt"));
    fs::write(&file_a, b"a-before").unwrap();
    fs::write(&file_b, b"b-before").unwrap();

    let (obs_a, obs_b) = (start_obs("call-a"), start_obs("call-b"));
    obs_a.state.lock().unwrap().record_pre_write(&file_a);
    obs_b.state.lock().unwrap().record_pre_write(&file_b);
    fs::write(&file_a, b"a-after").unwrap();
    fs::write(&file_b, b"b-after").unwrap();

    let rec_a = f.persist(obs_a, "thread-a", "call-a");
    let rec_b = f.persist(obs_b, "thread-b", "call-b");
    assert_eq!((rec_a.id.as_str(), rec_b.id.as_str()), ("amber1", "apple1"));
    assert_eq!(rec_a.files.len(), 1);
    assert_eq!(
        (rec_a.files[0].rel_path.as_str(), &rec_a.files[0].coverage),
        ("a.txt", &CoverageStatus::Complete)
    );
    assert_eq!(rec_b.files.len(), 1);
    assert_eq!(
        (rec_b.files[0].rel_path.as_str(), &rec_b.files[0].coverage),
        ("b.txt", &CoverageStatus::Complete)
    );
}

#[test]
fn concurrent_agents_same_file_marks_partial_coverage() {
    let f = TrackFixture::new();
    let shared = f.ws.join("shared.txt");
    fs::write(&shared, b"v0").unwrap();

    let (obs_a, obs_b) = (start_obs("call-a"), start_obs("call-b"));
    obs_a.state.lock().unwrap().record_pre_write(&shared);
    obs_b.state.lock().unwrap().record_pre_write(&shared);
    fs::write(&shared, b"v2").unwrap();

    assert!(
        !f.persist(obs_a, "thread-a", "call-a").files[0]
            .coverage
            .is_complete()
    );
    assert!(
        !f.persist(obs_b, "thread-b", "call-b").files[0]
            .coverage
            .is_complete()
    );
}

#[test]
fn captures_workspace_external_and_ephemeral_scopes_and_unattributed_user_shell() {
    let home = std::env::var_os("HOME").map(PathBuf::from).expect("HOME");
    let root = tempfile::tempdir_in(&home).expect("non-tmp root");
    let (workspace, external_dir, session_tmp) = (
        root.path().join("project"),
        root.path().join("outside"),
        root.path().join("session-tmp"),
    );
    for d in [&workspace, &external_dir, &session_tmp] {
        fs::create_dir_all(d).unwrap();
    }
    let store_dir = TempDir::new().expect("store");
    let (ws_file, ext_file, tmp_file) = (
        workspace.join("main.rs"),
        external_dir.join("notes.txt"),
        session_tmp.join("scratch.log"),
    );
    fs::write(&ws_file, b"old").unwrap();

    let obs = start_obs("call-shell");
    {
        let mut st = obs.state.lock().unwrap();
        for p in [&ws_file, &ext_file, &tmp_file] {
            st.record_pre_write(p);
        }
    }
    fs::write(&ws_file, b"new").unwrap();
    fs::write(&ext_file, b"outside-data").unwrap();
    fs::write(&tmp_file, b"temp-data").unwrap();

    let rec = obs
        .finish_and_persist(
            store_dir.path(),
            &workspace,
            Some(&session_tmp),
            sample_metadata("", "call-shell", workspace.clone()),
        )
        .expect("persist")
        .expect("record");
    assert_eq!(rec.id.as_str(), "shell1");
    assert!(rec.metadata.is_unattributed() && rec.metadata.thread_id.is_empty());
    assert_eq!(rec.files.len(), 3);
    for (suffix, scope) in [
        ("main.rs", ChangeScope::Workspace),
        ("notes.txt", ChangeScope::External),
        ("scratch.log", ChangeScope::Ephemeral),
    ] {
        assert_eq!(
            rec.files
                .iter()
                .find(|f| f.abs_path.ends_with(suffix))
                .unwrap()
                .scope,
            scope
        );
    }
}

#[test]
fn ipc_protocol_handles_write_and_sip_partial_markers() {
    let f = TrackFixture::new();
    let target = f.ws.join("hello.txt");
    fs::write(&target, b"before").unwrap();

    let state = Arc::new(Mutex::new(ObservationState::new(
        "ipc-call".into(),
        f.store.clone(),
        Arc::new(|_| true),
    )));
    let (mut client, server) = UnixStream::pair().expect("socketpair");
    let state_bg = Arc::clone(&state);
    let handle = std::thread::spawn(move || {
        serve_unix_message(server, |_, buf| {
            handle_framed_message(buf, &state_bg, false)
        })
    });
    let mut msg = vec![b'W'];
    msg.extend_from_slice(target.to_string_lossy().as_bytes());
    msg.push(0);
    std::io::Write::write_all(&mut client, &msg).unwrap();
    let mut ack = [0u8; 1];
    std::io::Read::read_exact(&mut client, &mut ack).unwrap();
    assert_eq!(ack, [1u8]);
    handle.join().unwrap();

    handle_framed_message(b"S/bin/rm\0", &state, false);
    fs::write(&target, b"after").unwrap();

    let rec = state
        .lock()
        .unwrap()
        .finalize_and_persist(
            &f.store,
            &f.ws,
            None,
            sample_metadata("t1", "ipc-call", f.ws.clone()),
        )
        .expect("persist")
        .expect("record");
    assert_eq!(rec.files.len(), 1);
    assert!(
        matches!(&rec.files[0].coverage, CoverageStatus::Partial { reason } if reason.contains("SIP-protected binary: /bin/rm"))
    );
}

#[test]
fn entry_receipts_do_not_follow_symlinks_or_count_unobserved_subtrees() {
    use codex_change_history::{PathEffectAction, PathEffectKind};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let f = TrackFixture::new();
    let source = f.ws.join("source");
    let dest = f.ws.join("dest");
    let alias = f.ws.join("link");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("untouched"), "before").unwrap();
    symlink(&source, &alias).unwrap();
    let state = Mutex::new(f.state("entry-frames"));
    for (op, path) in [(b'F', &alias), (b'R', &source), (b'R', &dest)] {
        let frame = [&[op][..], path.as_os_str().as_bytes(), &[0]].concat();
        handle_framed_message(&frame, &state, false);
    }
    fs::remove_file(&alias).unwrap();
    fs::rename(&source, &dest).unwrap();
    let rec = state
        .into_inner()
        .unwrap()
        .finalize_and_persist(
            &f.store,
            &f.ws,
            None,
            sample_metadata("agent", "entry-frames", f.ws.clone()),
        )
        .unwrap()
        .expect("directory endpoints");
    assert!(rec.files.is_empty());
    assert_eq!(
        rec.path_effects
            .iter()
            .map(|e| (&e.abs_path, e.kind, e.action, e.file_count))
            .collect::<Vec<_>>(),
        [
            (
                &dest,
                PathEffectKind::Directory,
                PathEffectAction::Add,
                None
            ),
            (
                &source,
                PathEffectKind::Directory,
                PathEffectAction::Delete,
                None
            ),
        ]
    );
}

#[test]
fn sandbox_read_policy_blocks_unreadable_paths() {
    let f = TrackFixture::new();
    let (allowed, secret) = (f.ws.join("ok.txt"), f.ws.join("secret.txt"));
    fs::write(&allowed, b"old").unwrap();
    fs::write(&secret, b"top-secret").unwrap();
    let secret_canon = fs::canonicalize(&secret).unwrap();

    let obs =
        WriteObserverSession::start("call-pol".into(), move |p| p != secret_canon).expect("obs");
    record_and_write(&obs, &allowed, b"new");
    record_and_write(&obs, &secret, b"mutated");

    let rec = f.persist(obs, "t1", "call-pol");
    assert_eq!(rec.files.len(), 1);
    assert_eq!(rec.files[0].rel_path, "ok.txt");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_seccomp_unotify_captures_dynamic_shell_and_rename_writes_without_git() {
    use std::io::{Read as _, Write as _};
    use std::os::fd::OwnedFd;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let f = TrackFixture::new();
    let (existing, deleted, unchanged) = (
        f.ws.join("target.txt"),
        f.ws.join("deleted.txt"),
        f.ws.join("unchanged.txt"),
    );
    fs::write(&existing, b"before\n").unwrap();
    fs::write(&deleted, b"removed\n").unwrap();
    fs::write(&unchanged, b"same\n").unwrap();

    let obs = start_obs("seccomp-e2e");
    let sock_path = obs.dir_path().join("observe.sock");
    let (mut signal, child_signal) = UnixStream::pair().unwrap();
    signal
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();

    let script = format!(
        "set -e; f='{}'; printf 'after\n' > \"$f.tmp\"; mv \"$f.tmp\" \"$f\"; printf 'new\n' > '{}'; rm '{}'; : >> '{}'; mkdir '{}'; printf r; read -r release",
        existing.display(),
        f.ws.join("created.txt").display(),
        deleted.display(),
        unchanged.display(),
        f.ws.join("empty").display(),
    );
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        drop(signal);
        let stdin = OwnedFd::from(child_signal.try_clone().unwrap());
        let stdout = OwnedFd::from(child_signal);
        crate::linux::install_filter_and_handoff(&sock_path);
        let code = Command::new("/bin/sh")
            .args(["-c", &script])
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .status()
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(1);
        unsafe { libc::_exit(code) };
    }
    drop(child_signal);
    let mut ready = [0; 1];
    signal.read_exact(&mut ready).unwrap();
    signal.write_all(b"release\n").unwrap();
    let mut status: libc::c_int = 0;
    unsafe { libc::waitpid(pid, &mut status, 0) };
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    assert_eq!(ready, *b"r");
    assert!(!f.store.exists());

    let rec = f.persist(obs, "thread-linux", "seccomp-e2e");
    assert_eq!(
        rec.path_effects,
        vec![codex_change_history::PathEffect {
            abs_path: f.ws.join("empty"),
            scope: ChangeScope::Workspace,
            kind: codex_change_history::PathEffectKind::Directory,
            action: codex_change_history::PathEffectAction::Add,
            file_count: Some(0),
        }]
    );
    let store = ChangeHistoryStore::open_existing(&f.store).unwrap();
    let target_ev = rec
        .files
        .iter()
        .find(|f| f.rel_path == "target.txt")
        .expect("target.txt");
    assert_eq!(
        store.read_file_state(&rec.id, &target_ev.before).unwrap(),
        FileSnapshot::Present(b"before\n".to_vec())
    );
    assert_eq!(
        store.read_file_state(&rec.id, &target_ev.after).unwrap(),
        FileSnapshot::Present(b"after\n".to_vec())
    );
    let created_ev = rec
        .files
        .iter()
        .find(|f| f.rel_path == "created.txt")
        .expect("created.txt");
    assert_eq!(
        store.read_file_state(&rec.id, &created_ev.before).unwrap(),
        FileSnapshot::Missing
    );
    assert_eq!(
        store.read_file_state(&rec.id, &created_ev.after).unwrap(),
        FileSnapshot::Present(b"new\n".to_vec())
    );
}

#[test]
fn concurrent_create_then_overwrite_marks_partial_coverage() {
    let f = TrackFixture::new();
    let new_file = f.ws.join("report.txt");
    let (obs_a, obs_b) = (start_obs("call-create-a"), start_obs("call-overwrite-b"));
    record_and_write(&obs_a, &new_file, b"from-a");
    record_and_write(&obs_b, &new_file, b"from-b");
    assert!(
        !f.persist(obs_a, "thread-a", "call-create-a").files[0]
            .coverage
            .is_complete()
    );
    assert!(
        !f.persist(obs_b, "thread-b", "call-overwrite-b").files[0]
            .coverage
            .is_complete()
    );
}

#[test]
fn mixed_authored_and_vcs_diagnostic_writes_persist_separate_records() {
    let f = TrackFixture::new();
    let (authored, restored) = (f.ws.join("a.rs"), f.ws.join("b.rs"));
    fs::write(&authored, b"old-a").unwrap();
    fs::write(&restored, b"dirty-b").unwrap();

    let obs = start_obs("call-mixed");
    {
        let mut st = obs.state.lock().unwrap();
        st.record_pre_write_with_provenance(&authored, PathOperation::Write, false);
        st.record_pre_write_with_provenance(&restored, PathOperation::Write, true);
    }
    fs::write(&authored, b"fmt-a").unwrap();
    fs::write(&restored, b"clean-b").unwrap();

    let rec = f.persist(obs, "thread-mix", "call-mixed");
    assert_eq!(rec.metadata.source_kind, ChangeSourceKind::ShellWrite);
    assert_eq!(rec.files.len(), 1);
    assert_eq!(rec.files[0].rel_path, "a.rs");

    let entries = ChangeHistoryStore::open_existing(&f.store)
        .unwrap()
        .list_entries()
        .unwrap();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .any(|e| e.source_kind == ChangeSourceKind::VcsDiagnostic
                && e.file_paths == vec!["b.rs"])
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_background_descendant_write_succeeds_after_settle() {
    use std::process::Command;

    let f = TrackFixture::new();
    let (bg_out, bg_tmp, bg_go) = (
        f.ws.join("bg_after_settle.txt"),
        f.ws.join("bg_after_settle.txt.tmp"),
        f.ws.join("bg_go"),
    );
    let obs = start_obs("seccomp-bg");
    let sock_path = obs.dir_path().join("observe.sock");

    let script = format!(
        "(i=0; while [ ! -f '{}' ] && [ $i -lt 100 ]; do i=$((i+1)); sleep 0.02; done; [ -f '{}' ] && printf 'ok' > '{}' && mv '{}' '{}') >/dev/null 2>&1 &",
        bg_go.display(),
        bg_go.display(),
        bg_tmp.display(),
        bg_tmp.display(),
        bg_out.display()
    );
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        crate::linux::install_filter_and_handoff(&sock_path);
        let code = Command::new("/bin/sh")
            .args(["-c", &script])
            .status()
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(1);
        unsafe { libc::_exit(code) };
    }
    let mut status: libc::c_int = 0;
    unsafe { libc::waitpid(pid, &mut status, 0) };
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);

    let _ = obs.finish_and_persist(
        &f.store,
        &f.ws,
        None,
        sample_metadata("thread-bg", "seccomp-bg", f.ws.clone()),
    );
    fs::write(&bg_go, b"go").unwrap();
    for _ in 0..30 {
        if bg_out.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(fs::read(&bg_out).expect("bg output"), b"ok");
}

#[test]
fn stop_before_finish_and_persist_preserves_pre_write_baselines() {
    let f = TrackFixture::new();
    let target = f.ws.join("timed_out.txt");
    fs::write(&target, b"before\n").unwrap();

    let obs = start_obs("timeout-call");
    record_and_write(&obs, &target, b"after-before-timeout\n");
    obs.stop();
    let record = f.persist(obs, "thread-t", "timeout-call");
    assert_eq!(record.files.len(), 1);
    assert_eq!(record.files[0].rel_path, "timed_out.txt");
}

#[test]
fn hard_ignore_skips_toolchain_caches_and_git_internals_without_concurrent_warnings() {
    let f = TrackFixture::new();
    let root = f._root.path();
    let session_tmp = root.join("session-tmp");
    let agent_work = root.join("fake-home/.local/state/agent-work");
    let go_cache = root.join("fake-home/.cache/go-build");
    let go_telemetry = root.join("fake-home/.config/go/telemetry");
    let npm_cache = root.join("fake-home/.npm/_cacache");
    let xdg_runtime = root.join("xdg-runtime");
    let (obs_a, obs_b) = (root.join("obs-a"), root.join("obs-b"));
    for dir in [
        &f.ws.join(".git"),
        &session_tmp,
        &agent_work,
        &go_cache,
        &go_telemetry,
        &npm_cache,
        &xdg_runtime,
        &obs_a,
        &obs_b,
    ] {
        fs::create_dir_all(dir).unwrap();
    }

    let (ws_file, git_index, stmp_file, agent_work_file) = (
        f.ws.join("app.rs"),
        f.ws.join(".git/index"),
        session_tmp.join("scratch.txt"),
        agent_work.join("notes.md"),
    );
    let (go_obj, telemetry_file, npm_entry, browser_lock) = (
        go_cache.join("00/build.a"),
        go_telemetry.join("count.v1"),
        npm_cache.join("index-v5/entry"),
        xdg_runtime.join("agent-browser/profile.lock"),
    );
    for p in [&go_obj, &npm_entry, &browser_lock] {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
    }

    let cache_roots = vec![go_cache, go_telemetry, npm_cache, xdg_runtime];
    let mut state_a = ObservationState::new_with_roots(
        "call-ignore-a".into(),
        obs_a,
        Some(f.ws.clone()),
        cache_roots.clone(),
        Arc::new(|_| true),
    );
    let mut state_b = ObservationState::new_with_roots(
        "call-ignore-b".into(),
        obs_b,
        Some(f.ws.clone()),
        cache_roots,
        Arc::new(|_| true),
    );

    for ignored in [
        &go_obj,
        &telemetry_file,
        &npm_entry,
        &browser_lock,
        &git_index,
    ] {
        state_a.record_pre_write(ignored);
        state_b.record_pre_write(ignored);
        fs::write(ignored, b"cached-or-locked\n").unwrap();
    }
    for kept in [&ws_file, &stmp_file, &agent_work_file] {
        state_a.record_pre_write(kept);
        fs::write(kept, b"authored\n").unwrap();
    }

    assert!(
        state_b
            .finalize_and_persist(
                &f.store,
                &f.ws,
                Some(&session_tmp),
                sample_metadata("t1", "call-ignore-b", f.ws.clone())
            )
            .unwrap()
            .is_none()
    );
    let rec_a = state_a
        .finalize_and_persist(
            &f.store,
            &f.ws,
            Some(&session_tmp),
            sample_metadata("t1", "call-ignore-a", f.ws.clone()),
        )
        .unwrap()
        .expect("authored");
    assert_eq!(rec_a.files.len(), 3);
    assert!(rec_a.files.iter().all(|file| file.coverage.is_complete()));
    assert!(
        rec_a
            .files
            .iter()
            .any(|f| f.scope == ChangeScope::Workspace && f.rel_path == "app.rs")
    );
    assert!(
        rec_a
            .files
            .iter()
            .any(|f| f.scope == ChangeScope::Ephemeral && f.abs_path.ends_with("scratch.txt"))
    );
    assert!(
        rec_a
            .files
            .iter()
            .any(|f| f.abs_path.ends_with("agent-work/notes.md"))
    );
}

#[test]
fn workspace_root_takes_precedence_over_ignored_cache_roots() {
    let f = TrackFixture::new();
    let cache_root = f._root.path().join(".cache/go-build");
    let ws = cache_root.join("checked-out-repo");
    let git_dir = ws.join(".git");
    fs::create_dir_all(&git_dir).unwrap();
    let (worktree_file, git_head) = (ws.join("lib.rs"), git_dir.join("HEAD"));

    let mut state = ObservationState::new_with_roots(
        "call-ws-prec".into(),
        f.obs_dir.clone(),
        Some(ws.clone()),
        vec![cache_root],
        Arc::new(|_| true),
    );
    state.record_pre_write(&worktree_file);
    state.record_pre_write(&git_head);
    fs::write(&worktree_file, b"pub fn ok() {}\n").unwrap();
    fs::write(&git_head, b"ref: refs/heads/main\n").unwrap();

    let rec = state
        .finalize_and_persist(
            &f.store,
            &ws,
            None,
            sample_metadata("t1", "call-ws-prec", ws.clone()),
        )
        .unwrap()
        .expect("capture");
    assert_eq!(rec.files.len(), 1);
    assert_eq!(rec.files[0].rel_path, "lib.rs");
}

#[test]
fn ignores_small_and_large_binaries_and_non_regular_files_without_snapshotting() {
    let f = TrackFixture::new();
    let (small_bin, large_bin, broken_link, subdir, replaced_with_link, text_file) = (
        f.ws.join("logs.sqlite-shm"),
        f.ws.join("mekugi-app-server"),
        f.ws.join("broken.link"),
        f.ws.join("subdir"),
        f.ws.join("replaced.txt"),
        f.ws.join("kept.txt"),
    );
    fs::create_dir_all(&subdir).unwrap();
    fs::write(&replaced_with_link, b"original text\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.ws.join("does-not-exist"), &broken_link).unwrap();

    let mut state = f.state("call-bin-only");
    for p in [
        &small_bin,
        &large_bin,
        &broken_link,
        &subdir,
        &replaced_with_link,
    ] {
        state.record_pre_write(p);
    }
    fs::write(&small_bin, b"SQLite format 3\0small-shm").unwrap();
    let mut elf_bytes = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
    elf_bytes.resize(8 * 1024 * 1024 + 4096, 0x90);
    fs::write(&large_bin, &elf_bytes).unwrap();
    #[cfg(unix)]
    {
        fs::remove_file(&replaced_with_link).unwrap();
        std::os::unix::fs::symlink(&small_bin, &replaced_with_link).unwrap();
    }

    let record = state
        .finalize_and_persist(
            &f.store,
            &f.ws,
            None,
            sample_metadata("t1", "call-bin-only", f.ws.clone()),
        )
        .unwrap()
        .expect("structural receipts");
    assert!(record.files.is_empty());
    assert_eq!(
        record
            .path_effects
            .iter()
            .map(|e| &e.abs_path)
            .collect::<Vec<_>>(),
        vec![&small_bin, &large_bin]
    );
    assert!(
        !f.store.join("blobs").exists()
            || fs::read_dir(f.store.join("blobs"))
                .unwrap()
                .next()
                .is_none()
    );

    let mut mixed = f.state("call-mixed");
    for p in [&small_bin, &large_bin, &text_file] {
        mixed.record_pre_write(p);
    }
    fs::write(&small_bin, b"SQLite format 3\0updated").unwrap();
    fs::write(&text_file, b"hello world\n").unwrap();

    let rec = mixed
        .finalize_and_persist(
            &f.store,
            &f.ws,
            None,
            sample_metadata("t1", "call-mixed", f.ws.clone()),
        )
        .unwrap()
        .expect("text edit");
    assert_eq!(rec.files.len(), 1);
    assert_eq!(
        (rec.files[0].rel_path.as_str(), &rec.files[0].coverage),
        ("kept.txt", &CoverageStatus::Complete)
    );
}

#[test]
fn large_utf8_text_file_still_reports_partial_size_limit_coverage() {
    let f = TrackFixture::new();
    let big_text = f.ws.join("large.log");
    let mut state = f.state("call-big-text");
    state.record_pre_write(&big_text);
    fs::write(&big_text, vec![b'x'; 8 * 1024 * 1024 + 128]).unwrap();

    let rec = state
        .finalize_and_persist(
            &f.store,
            &f.ws,
            None,
            sample_metadata("t1", "call-big-text", f.ws.clone()),
        )
        .unwrap()
        .expect("large text");
    assert_eq!(rec.files.len(), 1);
    assert!(
        matches!(&rec.files[0].coverage, CoverageStatus::Partial { reason } if reason.contains("capture limit"))
    );
}

#[test]
fn non_seccomp_pure_git_worktree_persists_as_vcs_diagnostic_while_mixed_stays_authored() {
    let f = TrackFixture::new();
    fs::create_dir_all(f.ws.join(".worktrees/task")).unwrap();
    let wt_file = f.ws.join(".worktrees/task/checked.txt");

    let run_case = |call: &str, thread: &str, path: &Path, summary: &str, op: &dyn Fn()| {
        let mut st = f.state(call);
        st.record_pre_write(path);
        op();
        let mut meta = sample_metadata(thread, call, f.ws.clone());
        meta.summary = Some(summary.to_string());
        st.finalize_and_persist(&f.store, &f.ws, None, meta)
            .unwrap()
            .expect(call)
    };

    let shell_wt = run_case(
        "call-wt-shell",
        "t1",
        &wt_file,
        "git worktree add .worktrees/task -b task",
        &|| fs::write(&wt_file, b"from worktree\n").unwrap(),
    );
    assert_eq!(
        shell_wt.metadata.source_kind,
        ChangeSourceKind::VcsDiagnostic
    );
    assert_eq!(shell_wt.files[0].rel_path, ".worktrees/task/checked.txt");

    let user_wt = run_case(
        "call-wt-user",
        "",
        &wt_file,
        "git worktree remove --force .worktrees/task && git branch -D task",
        &|| fs::remove_file(&wt_file).unwrap(),
    );
    assert_eq!(
        user_wt.metadata.source_kind,
        ChangeSourceKind::VcsDiagnostic
    );
    assert!(user_wt.metadata.is_unattributed());

    let sibling = f.ws.join("sibling.txt");
    let mixed = run_case(
        "call-wt-mixed",
        "t1",
        &sibling,
        "git worktree add .worktrees/task -b task && printf 'real edit\\n' > sibling.txt",
        &|| fs::write(&sibling, b"real edit\n").unwrap(),
    );
    assert_eq!(mixed.metadata.source_kind, ChangeSourceKind::ShellWrite);
    assert_eq!(mixed.files[0].rel_path, "sibling.txt");

    let entries = ChangeHistoryStore::open_existing(&f.store)
        .unwrap()
        .list_entries()
        .unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|e| (e.call_id.as_str(), e.source_kind))
            .collect::<Vec<_>>(),
        vec![
            ("call-wt-shell", ChangeSourceKind::VcsDiagnostic),
            ("call-wt-user", ChangeSourceKind::VcsDiagnostic),
            ("call-wt-mixed", ChangeSourceKind::ShellWrite),
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn sip_fallback_coverage_distinguishes_input_only_and_write_forms() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    for (script, culprit) in [
        ("/bin/ls", None),
        ("/usr/bin/env -i", None),
        ("/usr/bin/sort input", None),
        ("/usr/bin/uniq -c input", None),
        ("/usr/bin/git -C . rev-parse --local-env-vars", None),
        ("/usr/bin/git checkout -- input", Some("/usr/bin/git")),
        ("/usr/bin/env /bin/cp input copy", Some("/usr/bin/env")),
        ("/usr/bin/sort -ro output input", Some("/usr/bin/sort")),
        ("/usr/bin/uniq -- input output", Some("/usr/bin/uniq")),
    ] {
        let workspace = TempDir::new().unwrap();
        let ws = workspace.path().canonicalize().unwrap();
        fs::write(ws.join("input"), "one\ntwo\n").unwrap();
        if culprit == Some("/usr/bin/git") {
            for args in [&["init", "-q"][..], &["add", "input"]] {
                assert!(
                    Command::new("/usr/bin/git")
                        .env_clear()
                        .env("HOME", &ws)
                        .env("PATH", "/usr/bin:/bin")
                        .args(args)
                        .current_dir(&ws)
                        .env("GIT_CONFIG_NOSYSTEM", "1")
                        .env("GIT_CONFIG_GLOBAL", "/dev/null")
                        .status()
                        .unwrap()
                        .success()
                );
            }
            let hook = ws.join(".git/hooks/post-checkout");
            fs::write(&hook, "#!/bin/sh\nprintf regenerated > version.txt\n").unwrap();
            fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let store = TempDir::new().unwrap();
        let obs = WriteObserverSession::start_with_workspace(
            "sip-coverage".into(),
            Some(ws.clone()),
            |_| true,
        )
        .unwrap();
        let wrapped = obs
            .wrap_command(
                &[
                    "/bin/bash".into(),
                    "--noprofile".into(),
                    "--norc".into(),
                    "-c".into(),
                    format!("{script} && printf observed > marker"),
                ],
                None,
            )
            .unwrap();
        let output = Command::new(&wrapped.argv[0])
            .args(&wrapped.argv[1..])
            .env_clear()
            .env("HOME", &ws)
            .env("PATH", "/usr/bin:/bin")
            .envs(wrapped.env)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(&ws)
            .output()
            .unwrap();
        assert!(output.status.success(), "{script}: {output:?}");
        let record = obs
            .finish_and_persist(
                store.path(),
                &ws,
                None,
                sample_metadata("thread", "sip-coverage", ws.clone()),
            )
            .unwrap()
            .unwrap();
        if culprit == Some("/usr/bin/git") {
            assert_eq!(fs::read(ws.join("version.txt")).unwrap(), b"regenerated");
        }
        let marker = record
            .files
            .iter()
            .find(|f| f.rel_path == "marker")
            .unwrap();
        match (&marker.coverage, culprit) {
            (CoverageStatus::Complete, None) => {}
            (CoverageStatus::Partial { reason }, None) if script.starts_with("/usr/bin/git ") => {
                for cause in reason.split("; ") {
                    assert!(
                        matches!(
                            cause,
                            "executed SIP-protected binary: /bin/sh"
                                | "executed SIP-protected binary: /bin/bash"
                        ),
                        "{script}: {cause}"
                    );
                }
            }
            (CoverageStatus::Partial { reason }, Some(path)) => assert!(reason.contains(path)),
            actual => panic!("{script}: unexpected coverage {actual:?}"),
        }
    }
}

#[cfg(test)]
mod bug_properties {
    use crate::git_argv::is_vcs_diagnostic_git_argv;

    struct SplitMix64(u64);
    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn usize(&mut self, max: usize) -> usize {
            (self.next_u64() as usize) % max
        }
    }

    /// Property test for 3ab781f271 & 40be45866d: git worktree mutations are always VCS diagnostics
    /// regardless of ancestor flag or global git flags; direct git writers are diagnostic only when
    /// !ancestor; read-only git subcommands are never VCS diagnostics.
    #[test]
    fn prop_git_argv_vcs_diagnostic_classification() {
        let mut rng = SplitMix64(0x3ab7_81f2_7100_0001);
        let value_flags: [&[u8]; 4] = [b"-C", b"-c", b"--git-dir", b"--work-tree"];
        let bool_flags: [&[u8]; 3] = [b"--no-pager", b"--bare", b"--literal-pathspecs"];
        let worktree_ops: [&[u8]; 7] = [
            b"add", b"remove", b"move", b"repair", b"prune", b"lock", b"unlock",
        ];
        let direct_writers: [&[u8]; 11] = [
            b"checkout",
            b"switch",
            b"restore",
            b"reset",
            b"merge",
            b"rebase",
            b"pull",
            b"stash",
            b"cherry-pick",
            b"revert",
            b"clean",
        ];
        let readonly_ops: [&[u8]; 6] =
            [b"status", b"log", b"diff", b"show", b"rev-parse", b"branch"];

        for case in 0..256 {
            let mut prefix: Vec<&[u8]> = vec![b"git"];
            let flag_count = rng.usize(4);
            for _ in 0..flag_count {
                if rng.usize(2) == 0 {
                    prefix.push(value_flags[rng.usize(value_flags.len())]);
                    prefix.push(b"/tmp/some repo");
                } else {
                    prefix.push(bool_flags[rng.usize(bool_flags.len())]);
                }
            }

            let wt_op = worktree_ops[rng.usize(worktree_ops.len())];
            let mut wt_argv = prefix.clone();
            wt_argv.push(b"worktree");
            wt_argv.push(wt_op);
            wt_argv.push(b"/tmp/wt");
            assert!(
                is_vcs_diagnostic_git_argv(wt_argv.iter().copied(), false),
                "case {case}: worktree {wt_op:?} should be diagnostic (ancestor=false)"
            );
            assert!(
                is_vcs_diagnostic_git_argv(wt_argv.iter().copied(), true),
                "case {case}: worktree {wt_op:?} should be diagnostic (ancestor=true)"
            );

            let writer = direct_writers[rng.usize(direct_writers.len())];
            let mut wr_argv = prefix.clone();
            wr_argv.push(writer);
            assert!(
                is_vcs_diagnostic_git_argv(wr_argv.iter().copied(), false),
                "case {case}: writer {writer:?} should be diagnostic (ancestor=false)"
            );
            assert!(
                !is_vcs_diagnostic_git_argv(wr_argv.iter().copied(), true),
                "case {case}: writer {writer:?} must not be diagnostic when ancestor=true"
            );

            let ro = readonly_ops[rng.usize(readonly_ops.len())];
            let mut ro_argv = prefix;
            ro_argv.push(ro);
            assert!(
                !is_vcs_diagnostic_git_argv(ro_argv.iter().copied(), false),
                "case {case}: read-only {ro:?} must not be diagnostic"
            );
            assert!(
                !is_vcs_diagnostic_git_argv(ro_argv.iter().copied(), true),
                "case {case}: read-only {ro:?} must not be diagnostic (ancestor=true)"
            );
        }
    }
}
