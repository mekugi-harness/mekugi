#![cfg(any(target_os = "linux", target_os = "macos"))]

#[ctor::ctor]
fn dispatch_observer_wrapper() {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(
            codex_exec_track::CODEX_EXEC_OBSERVE_ARG1,
        ))
    {
        codex_exec_track::run_observe_wrapper_main();
    }
}

#[test]
fn git_worktree_and_checkout_writes_are_diagnostic_and_sibling_is_authored() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use codex_change_history::ChangeAuthor;
    use codex_change_history::ChangeHistoryStore;
    use codex_change_history::ChangeMetadata;
    use codex_change_history::ChangeSourceKind;
    use codex_exec_track::WriteObserverSession;
    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    let workspace = TempDir::new().expect("workspace");
    let store_dir = TempDir::new().expect("store");
    let ws = workspace.path();

    let obs = WriteObserverSession::start("git-wt".to_string(), |_| true).unwrap();
    let self_exe = std::env::current_exe().expect("test executable");
    // The macOS backend resolves /bin/bash to the installed non-SIP bash.
    let script = "git worktree add .worktrees/wt -b wt-branch && printf 'authored\n' > sibling.txt && git checkout -- tracked.txt && git worktree remove --force .worktrees/wt \
        && git --config-env color.ui=TEST_GIT_COLOR checkout -- separate.txt \
        && git --config-env=color.ui=TEST_GIT_COLOR checkout -- attached.txt";
    let argv = ["/bin/bash", "-c", script].map(String::from);
    let wrapped = obs
        .wrap_command(&argv, Some(&self_exe))
        .expect("wrapped command");
    let sep = wrapped.argv.iter().position(|word| word == "--").unwrap();
    let shell = &wrapped.argv[sep + 1];
    #[cfg(target_os = "macos")]
    {
        let hint = "git_provenance requires an instrumentable Bash and Git on macOS: install Homebrew bash and git, then put Homebrew Git first on PATH";
        assert_ne!(shell, "/bin/bash", "{hint}: using stock /bin/bash");
        let git = Command::new(shell)
            .args(["-c", "type -P git"])
            .output()
            .expect("resolve Git on the fixture's PATH");
        assert!(git.status.success(), "{hint}: git not found");
        let git = std::path::Path::new(std::str::from_utf8(&git.stdout).unwrap().trim_end())
            .canonicalize()
            .expect("canonical Git executable");
        assert!(
            git != std::path::Path::new("/usr/bin/git"),
            "{hint}: using stock {}",
            git.display()
        );
    }

    let run_git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(ws)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    let checkout_files = ["tracked.txt", "separate.txt", "attached.txt"];
    for name in checkout_files {
        fs::write(ws.join(name), b"v1\n").unwrap();
    }
    run_git(&["add", "--all"]);
    run_git(&["commit", "-m", "init"]);
    for name in checkout_files {
        fs::write(ws.join(name), b"dirty\n").unwrap();
    }

    let hook = ws.join(".git/hooks/post-checkout");
    // Persist evidence of a worktree descendant write even after its checkout
    // is removed. A path checkout in the main worktree must not touch it.
    fs::write(
        &hook,
        format!("#!{shell}\nif [ \"$3\" = 1 ]; then printf 'hook\\n' > \"$HOOK_OUTPUT\"; fi\n"),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let status = Command::new(&wrapped.argv[0])
        .args(&wrapped.argv[1..])
        .envs(wrapped.env)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("TEST_GIT_COLOR", "never")
        .env("HOOK_OUTPUT", ws.join("checkout-hook.txt"))
        .current_dir(ws)
        .status()
        .expect("observed shell");
    assert!(status.success());

    let authored = obs
        .finish_and_persist(
            store_dir.path(),
            ws,
            None,
            ChangeMetadata {
                author: Some(ChangeAuthor::from_thread_id("thread-wt")),
                thread_id: "thread-wt".into(),
                session_id: "session".into(),
                turn_id: "turn".into(),
                call_id: "git-wt".into(),
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: ws.to_path_buf(),
                created_at: 0,
                exit_code: Some(0),
                summary: None,
                claim_key: None,
            },
        )
        .unwrap()
        .expect("authored record for sibling edit");

    assert_eq!(authored.metadata.source_kind, ChangeSourceKind::ShellWrite);
    let authored_paths: Vec<_> = authored.files.iter().map(|f| f.rel_path.as_str()).collect();
    assert_eq!(authored_paths, vec!["sibling.txt"]);

    let store = ChangeHistoryStore::open_existing(store_dir.path()).unwrap();
    let entries = store.list_entries().unwrap();
    let vcs = entries
        .iter()
        .find(|e| e.source_kind == ChangeSourceKind::VcsDiagnostic)
        .expect("vcs diagnostic record for worktree and checkout");
    for name in checkout_files {
        assert!(vcs.file_paths.iter().any(|p| p == name), "{name}");
    }
    assert!(vcs.file_paths.iter().any(|p| p == "checkout-hook.txt"));
}
