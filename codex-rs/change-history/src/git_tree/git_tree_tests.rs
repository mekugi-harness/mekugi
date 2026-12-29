use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::GitAction;
use super::GitActivity;
use super::GitSnapshot;
use super::GitWorkspace;
use super::checked;
use super::git;
use crate::ChangeHistoryStore;
use crate::ChangeId;
use crate::EntryKind;
use crate::FileEvidence;
use crate::FileSnapshot;
use crate::FileState;

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    private: PathBuf,
    store: ChangeHistoryStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("repo");
        fs::create_dir(&root).expect("create worktree");
        git_in(&root, &["init", "--template=", "-q"]);
        Self {
            root,
            private: dir.path().join("private"),
            store: ChangeHistoryStore::open(dir.path().join("store")).expect("open store"),
            _dir: dir,
        }
    }

    fn snapshot(&self) -> GitSnapshot {
        self.capture(GitActivity::default())
    }

    fn capture(&self, activity: GitActivity) -> GitSnapshot {
        GitWorkspace::snapshot(&self.root, &self.private, |_| true, activity).expect("snapshot")
    }

    fn compare(&self, before: &GitSnapshot, after: &GitSnapshot) -> Vec<FileEvidence> {
        GitWorkspace::compare(&self.root, &self.private, before, after, &self.store)
            .expect("compare")
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.root.join(path), bytes).expect("write")
    }

    fn bytes(&self, state: &FileState) -> FileSnapshot {
        self.store
            .read_file_state(&ChangeId::new("a", 1).expect("id"), state)
            .expect("staged blob")
    }
}

fn git_in(root: &Path, args: &[&str]) -> Vec<u8> {
    checked(
        git(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args),
    )
    .expect("fixture Git")
}

#[test]
fn discovers_nearest_worktree_root() {
    let f = Fixture::new();
    let root = f.root.canonicalize().expect("resolve");
    assert_eq!(
        GitWorkspace::discover(&root).expect("discover"),
        Some(root.clone())
    );
    let child = root.join("child");
    fs::create_dir(&child).expect("child");
    assert_eq!(
        GitWorkspace::discover(&child).expect("subdir"),
        Some(root.clone())
    );
    assert_eq!(
        GitWorkspace::discover(f._dir.path()).expect("non-repository"),
        None
    );
    let bare = f._dir.path().join("bare");
    git_in(f._dir.path(), &["init", "--bare", "--template=", "bare"]);
    assert_eq!(GitWorkspace::discover(&bare).expect("bare"), None);

    git_in(&root, &["commit", "--allow-empty", "-m", "initial"]);
    git_in(&root, &["worktree", "add", "--detach", "../linked"]);
    let linked = f._dir.path().join("linked").canonicalize().expect("linked");
    assert_eq!(
        GitWorkspace::discover(&linked).expect("linked root"),
        Some(linked)
    );
    git_in(
        &child,
        &[
            "init",
            "--template=",
            "--separate-git-dir=../../modules-admin",
        ],
    );
    assert_eq!(
        GitWorkspace::discover(&child).expect("submodule-style gitfile"),
        Some(child)
    );
}

#[test]
fn worktree_transitions_exclude_only_clean_git_files() {
    let f = Fixture::new();
    f.write("tracked", "initial\n");
    f.write("other", "original\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "initial"]);
    let activity = GitActivity {
        worktrees: true,
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    let nested = ".worktrees/upload tray";
    git_in(&f.root, &["worktree", "add", "--detach", nested, "HEAD"]);
    let added = f.capture(activity.clone());
    assert!(f.compare(&before, &added).is_empty());

    f.write(".worktrees/upload tray/other", "edited\n");
    f.write("sibling", "real edit\n");
    let edited = f.capture(activity.clone());
    for baseline in [&before, &added] {
        let changes = f.compare(baseline, &edited);
        assert_eq!(
            changes
                .iter()
                .map(|f| f.rel_path.as_str())
                .collect::<Vec<_>>(),
            [".worktrees/upload tray/other", "sibling"]
        );
    }
    git_in(&f.root, &["worktree", "move", nested, "moved"]);
    let moved = f.capture(activity.clone());
    let changes = f.compare(&edited, &moved);
    assert_eq!(
        changes
            .iter()
            .map(|f| f.rel_path.as_str())
            .collect::<Vec<_>>(),
        [".worktrees/upload tray/other", "moved/other"]
    );
    git_in(&f.root, &["worktree", "remove", "--force", "moved"]);
    let removed = f.capture(activity);
    let changes = f.compare(&moved, &removed);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].rel_path, "moved/other");
    // Comparisons also work when the original checkout no longer exists.
    assert!(f.compare(&before, &added).is_empty());
}

#[test]
fn cherry_pick_and_rebase_keep_unrelated_edits() {
    let f = Fixture::new();
    f.write("base", "old\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "base"]);
    git_in(&f.root, &["branch", "topic"]);
    f.write("incoming", "upstream\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "upstream"]);
    git_in(&f.root, &["branch", "upstream"]);
    git_in(&f.root, &["switch", "topic"]);
    f.write("local", "local\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "local"]);
    let activity = GitActivity {
        update: true,
        ..Default::default()
    };
    for action in ["cherry-pick", "rebase"] {
        git_in(&f.root, &["reset", "--hard", "topic"]);
        git_in(&f.root, &["switch", "--detach", "topic"]);
        let before = f.capture(activity.clone());
        git_in(&f.root, &[action, "upstream"]);
        f.write("base", "edited\n");
        let changes = f.compare(&before, &f.capture(activity.clone()));
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].rel_path, "base");
        assert_eq!(
            f.bytes(&changes[0].after),
            FileSnapshot::Present(b"edited\n".to_vec())
        );
    }
}

#[test]
fn moving_head_keeps_dirty_bytes_even_when_index_entry_is_unchanged() {
    let f = Fixture::new();
    f.write("tracked", "base\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "base"]);
    f.write("incoming", "new\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "next"]);
    f.write("tracked", "dirty\n");
    let activity = GitActivity {
        update: true,
        standalone: Some((GitAction::Restore, f.root.clone())),
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    git_in(&f.root, &["reset", "--hard", "HEAD~1"]);
    let files = f.compare(&before, &f.capture(activity));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "tracked");
    assert_eq!(
        f.bytes(&files[0].before),
        FileSnapshot::Present(b"dirty\n".to_vec())
    );
}

#[test]
fn standalone_git_actions_verify_index_and_stash() {
    let f = Fixture::new();
    f.write("tracked", "base\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "base"]);
    f.write("tracked", "dirty\n");
    f.write("untracked", "local\n");
    for (action, args) in [
        (GitAction::StashPush, ["stash", "push"]),
        (GitAction::StashApply, ["stash", "pop"]),
        (GitAction::Restore, ["restore", "tracked"]),
        (GitAction::Clean, ["clean", "-f"]),
    ] {
        let activity = GitActivity {
            standalone: Some((action, f.root.clone())),
            ..Default::default()
        };
        let before = f.capture(activity.clone());
        git_in(&f.root, &args);
        let after = f.capture(activity);
        assert_ne!(before.token, after.token);
        assert!(f.compare(&before, &after).is_empty(), "{action:?}");
    }
}

#[test]
fn normal_commit_and_staging_are_not_checkout_evidence() {
    let f = Fixture::new();
    let before = f.snapshot();
    f.write("authored", "original\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "authored"]);
    let files = f.compare(&before, &f.snapshot());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "authored");
}

#[test]
fn private_index_keeps_working_bytes_and_user_git_state() {
    let f = Fixture::new();
    f.write(".gitattributes", "*.txt text eol=lf\n");
    f.write("dirty.txt", "staged\n");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "initial"]);
    git_in(
        &f.root,
        &["update-index", "--assume-unchanged", "dirty.txt"],
    );
    git_in(&f.root, &["config", "core.fileMode", "false"]);
    git_in(
        &f.root,
        &["config", "core.fsmonitor", "nonexistent-monitor"],
    );
    fs::create_dir_all(f.root.join(".git/info")).expect("Git exclude directory");
    f.write(".git/info/exclude", "new*\n");
    let index = fs::read(f.root.join(".git/index")).expect("user index");
    let objects = git_in(&f.root, &["count-objects", "-v"]);
    let head = git_in(&f.root, &["rev-parse", "HEAD"]);
    f.write("dirty.txt", "before\r\n");
    let before = f.snapshot();
    f.write("dirty.txt", "after\r\n");
    let untracked = "new\t\nfile";
    f.write(untracked, b"\0\xff");
    let middle = f.snapshot();
    f.write("dirty.txt", "last\n");
    fs::remove_file(f.root.join(untracked)).expect("remove");
    let after = f.snapshot();

    // Overlapping invocations retain independent before-trees. Comparison no
    // longer uses the live workspace or the most recently refreshed index.
    let first = f.compare(&before, &middle);
    assert_eq!(first.len(), 2);
    assert_eq!(
        f.bytes(&first[0].before),
        FileSnapshot::Present(b"before\r\n".to_vec())
    );
    assert_eq!(
        f.bytes(&first[0].after),
        FileSnapshot::Present(b"after\r\n".to_vec())
    );
    assert_eq!(first[1].rel_path.as_str(), untracked);
    assert_eq!(first[1].before, FileState::Missing);
    assert_eq!(
        f.bytes(&first[1].after),
        FileSnapshot::Present(vec![0, 255])
    );

    let outer = f.compare(&before, &after);
    assert_eq!(outer.len(), 1);
    assert_eq!(
        f.bytes(&outer[0].before),
        FileSnapshot::Present(b"before\r\n".to_vec())
    );
    assert_eq!(
        f.bytes(&outer[0].after),
        FileSnapshot::Present(b"last\n".to_vec())
    );
    assert!(f.compare(&after, &f.snapshot()).is_empty());
    assert_eq!(
        fs::read(f.root.join(".git/index")).expect("user index"),
        index
    );
    assert_eq!(git_in(&f.root, &["count-objects", "-v"]), objects);
    assert_eq!(git_in(&f.root, &["rev-parse", "HEAD"]), head);
}

#[test]
fn honors_exclusions_across_nested_checkouts_and_ignore_changes() {
    let f = Fixture::new();
    let nested = f.root.join("nested");
    fs::create_dir(&nested).expect("nested dir");
    git_in(&nested, &["init", "--template="]);
    fs::create_dir(nested.join("build")).expect("nested build");
    f.write("nested/build/tracked", "excluded");
    f.write("nested/secret", "excluded");
    f.write("nested/local", "edit me");
    git_in(&nested, &["add", "."]);
    git_in(&nested, &["commit", "-m", "nested"]);
    f.write(".gitignore", "build/\nlocal.env\n");
    f.write("nested/.ignore", "secret\n");
    f.write("local.env", "already present");
    f.write("old-visible", "already present");
    let allowed = |path: &Path| !path.ends_with("tracked") && !path.ends_with("secret");
    let before = GitWorkspace::snapshot(&f.root, &f.private, allowed, GitActivity::default())
        .expect("ignored contents need no read");
    f.write(".gitignore", "build/\nold-visible\n");
    f.write("nested.local", "outside");
    f.write("nested/local", "modified");
    f.write("nested/secret", "never snapshot");
    let after = GitWorkspace::snapshot(&f.root, &f.private, allowed, GitActivity::default())
        .expect("snapshot");
    let paths: Vec<_> = f
        .compare(&before, &after)
        .into_iter()
        .map(|f| f.rel_path)
        .collect();
    assert_eq!(paths, [".gitignore", "nested.local", "nested/local"]);
}

#[cfg(unix)]
fn make_fifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn sockets_and_fifos_leave_neighboring_edits_intact() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixListener;

    let f = Fixture::new();
    f.write("file", "before");
    let initial = f.snapshot();
    let _listener = UnixListener::bind(f.root.join("dev.sock")).expect("bind socket");
    make_fifo(&f.root.join(std::ffi::OsStr::from_bytes(b"pipe-\xff")));
    let before = f.snapshot();
    assert!(f.compare(&initial, &before).is_empty());

    f.write("file", "changed");
    let files = f.compare(&before, &f.snapshot());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "file");
    assert_eq!(
        f.bytes(&files[0].before),
        FileSnapshot::Present(b"before".to_vec())
    );
    assert_eq!(
        f.bytes(&files[0].after),
        FileSnapshot::Present(b"changed".to_vec())
    );
}

#[cfg(unix)]
#[test]
fn pinned_fifo_cannot_establish_absence_for_a_file_or_link() {
    let f = Fixture::new();
    let path = f.root.join("entry");
    f.write("entry", "before");
    let file = f.snapshot();
    fs::remove_file(&path).unwrap();
    make_fifo(&path);
    let fifo = f.snapshot();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("target", &path).unwrap();
    let link = f.snapshot();

    for (before, after) in [(&file, &fifo), (&fifo, &link)] {
        let error = GitWorkspace::compare(&f.root, &f.private, before, after, &f.store)
            .expect_err("a special file cannot be rewound as a missing path");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}

#[cfg(unix)]
#[test]
fn direct_and_linked_fifo_ignore_rules_are_unverifiable() {
    let f = Fixture::new();
    f.write("secret", "requires verified rules");
    let rules = f.root.join(".ignore");
    make_fifo(&rules);
    assert!(GitWorkspace::snapshot(&f.root, &f.private, |_| true, GitActivity::default()).is_err());

    fs::rename(&rules, f.root.join("rules")).unwrap();
    std::os::unix::fs::symlink("rules", &rules).unwrap();
    assert!(GitWorkspace::snapshot(&f.root, &f.private, |_| true, GitActivity::default()).is_err());
}

#[cfg(unix)]
#[test]
fn linked_ignore_rules_only_read_an_admitted_workspace_file() {
    let f = Fixture::new();
    f.write("rules", "secret\n");
    f.write("secret", "excluded contents");
    let link = f.root.join(".ignore");
    std::os::unix::fs::symlink("rules", &link).expect("link rules");
    GitWorkspace::snapshot(
        &f.root,
        &f.private,
        |p| !p.ends_with("secret"),
        GitActivity::default(),
    )
    .expect("linked rule excludes the secret before reading it");
    let denied = GitWorkspace::snapshot(
        &f.root,
        &f.private,
        |p| !p.ends_with("rules"),
        GitActivity::default(),
    );
    assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    let outside = f._dir.path().join("rules");
    fs::write(&outside, "secret\n").unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(outside, link).unwrap();
    assert!(GitWorkspace::snapshot(&f.root, &f.private, |_| true, GitActivity::default()).is_err());
}

#[test]
fn failed_acquisition_and_store_errors_cannot_establish_absence() {
    let f = Fixture::new();
    f.write("file", "before");
    let before = f.snapshot();
    f.write("file", "after");
    for denied in ["file", ".gitignore"] {
        let error = GitWorkspace::snapshot(
            &f.root,
            &f.private,
            |p| !p.ends_with(denied),
            GitActivity::default(),
        )
        .expect_err("must be incomplete");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
    let after = f.snapshot();
    fs::remove_dir(f.store.root().join("blobs")).expect("simulate unavailable storage");
    assert!(GitWorkspace::compare(&f.root, &f.private, &before, &after, &f.store).is_err());
}

#[cfg(unix)]
#[test]
fn snapshots_link_targets_and_only_the_git_executable_bit() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;

    let f = Fixture::new();
    f.write("file", b"same");
    let file = f.root.join("file");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).expect("mode");
    let link = f.root.join("link");
    symlink("first-missing", &link).expect("symlink");
    let before = f.snapshot();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("mode");
    assert!(f.compare(&before, &f.snapshot()).is_empty());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o754)).expect("mode");
    fs::remove_file(&link).expect("unlink");
    symlink("second-missing", &link).expect("retarget");
    let files = f.compare(&before, &f.snapshot());
    assert_eq!(files.len(), 2);
    assert_eq!(
        files[0].before.entry_kind(),
        Some(&EntryKind::GitRegular { executable: false })
    );
    assert_eq!(
        files[0].after.entry_kind(),
        Some(&EntryKind::GitRegular { executable: true })
    );
    assert_eq!(files[1].before.entry_kind(), Some(&EntryKind::Symlink));
    assert_eq!(
        f.bytes(&files[1].before),
        FileSnapshot::Present(b"first-missing".to_vec())
    );
    assert_eq!(
        f.bytes(&files[1].after),
        FileSnapshot::Present(b"second-missing".to_vec())
    );
}

#[test]
fn concurrent_first_scans_use_one_private_index_and_deduplicate_objects() {
    let f = Fixture::new();
    f.write("file", b"contents");
    let pins = std::thread::scope(|s| {
        let first = s.spawn(|| f.snapshot());
        let second = s.spawn(|| f.snapshot());
        [first.join().expect("first"), second.join().expect("second")]
    });
    assert_eq!(pins[0], pins[1]);
    let object_count = || git_in(&f.private.join("index.git"), &["count-objects", "-v"]);
    let cold = object_count();
    assert!(f.compare(&pins[0], &f.snapshot()).is_empty());
    assert_eq!(object_count(), cold);
}

#[test]
#[ignore = "stages and verifies a 4 GiB binary"]
fn retains_a_replaced_four_gibibyte_blob() {
    let f = Fixture::new();
    let mut big = fs::File::create(f.root.join("binary")).expect("open");
    big.write_all(b"large\0").expect("header");
    let size = 1_u64 << 32;
    big.set_len(size).expect("sparse contents");
    drop(big);
    let before = f.snapshot();
    f.write("binary", b"\0replacement");
    let files = f.compare(&before, &f.snapshot());
    assert_eq!(files.len(), 1);
    assert!(
        matches!(files[0].before, FileState::Entry { byte_len, is_binary: true, .. } if byte_len == size)
    );
    f.store
        .copy_file_state(
            &ChangeId::new("a", 1).expect("id"),
            &files[0].before,
            io::sink(),
        )
        .expect("verify all retained bytes");
    assert_eq!(
        f.bytes(&files[0].after),
        FileSnapshot::Present(b"\0replacement".to_vec())
    );
}
