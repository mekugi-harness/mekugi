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
        let fixture = Self::plain();
        git_in(&fixture.root, &["init", "--template=", "-q"]);
        fixture
    }

    fn plain() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).expect("create worktree");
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
            .files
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
fn pins_launch_directory_without_scanning_git_metadata_or_broad_roots() {
    let f = Fixture::new();
    let root = f.root.canonicalize().expect("resolve");
    assert_eq!(
        GitWorkspace::discover(&root, &[]).expect("discover"),
        Some(root.clone())
    );
    let child = root.join("child");
    fs::create_dir(&child).expect("child");
    assert_eq!(
        GitWorkspace::discover(&child, &[]).expect("subdir"),
        Some(child.clone())
    );
    assert_eq!(
        GitWorkspace::discover(f._dir.path(), &[]).expect("non-repository"),
        Some(f._dir.path().canonicalize().unwrap())
    );
    assert_eq!(
        GitWorkspace::discover(&root.join(".git"), &[]).unwrap(),
        None
    );
    assert_eq!(
        GitWorkspace::discover(&std::env::temp_dir(), &[]).unwrap(),
        None
    );
    assert_eq!(
        GitWorkspace::discover(root.ancestors().last().unwrap(), &[]).unwrap(),
        None
    );
    #[cfg(unix)]
    for dir in [Path::new("/tmp"), Path::new("/var/tmp")] {
        if dir.is_dir() {
            assert_eq!(GitWorkspace::discover(dir, &[]).unwrap(), None);
        }
    }
    let bare = f._dir.path().join("bare");
    git_in(f._dir.path(), &["init", "--bare", "--template=", "bare"]);
    assert_eq!(GitWorkspace::discover(&bare, &[]).expect("bare"), None);

    git_in(&root, &["commit", "--allow-empty", "-m", "initial"]);
    git_in(&root, &["worktree", "add", "--detach", "../linked"]);
    let linked = f._dir.path().join("linked").canonicalize().expect("linked");
    assert_eq!(
        GitWorkspace::discover(&linked, &[]).expect("linked root"),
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
        GitWorkspace::discover(&child, &[]).expect("submodule-style gitfile"),
        Some(child)
    );
}

#[cfg(unix)]
#[test]
fn private_history_under_a_symlinked_home_is_not_a_capture_root() {
    let f = Fixture::new();
    let alias = f._dir.path().join("alias");
    std::os::unix::fs::symlink(&f.root, &alias).unwrap();
    let history = alias.join("change-history/session");
    assert_eq!(GitWorkspace::discover(&f.root, &[&history]).unwrap(), None);
    fs::create_dir_all(history.join("blobs")).unwrap();
    assert_eq!(
        GitWorkspace::discover(&history.join("blobs"), &[&history]).unwrap(),
        None
    );
    assert_eq!(GitWorkspace::discover(&f.root, &[&history]).unwrap(), None);
}

#[cfg(unix)]
#[test]
fn redirected_launch_is_rejected_before_indexing() {
    let f = Fixture::plain();
    f.write("local", "original");
    f.snapshot();
    let other = f._dir.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("private"), "do not index").unwrap();
    fs::rename(&f.root, f._dir.path().join("saved")).unwrap();
    std::os::unix::fs::symlink(other, &f.root).unwrap();
    let after = GitWorkspace::snapshot(&f.root, &f.private, |_| true, GitActivity::default());
    assert_eq!(
        git_in(&f.private.join("index.git"), &["ls-files"]),
        b"local\n"
    );
    assert!(after.is_err());
}

#[test]
fn bare_git_data_under_plain_launch_is_not_an_edit() {
    let f = Fixture::plain();
    let before = f.snapshot();
    git_in(&f.root, &["init", "--bare", "--template=", "mirror"]);
    f.write("authored", "write");
    let mirror = f.root.join("mirror");
    let after = GitWorkspace::snapshot(
        &f.root,
        &f.private,
        |path| path == mirror || !path.starts_with(&mirror),
        GitActivity::default(),
    )
    .expect("do not inventory Git administration files");
    let files = f.compare(&before, &after);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "authored");
}

#[test]
fn plain_launch_recognizes_nested_switch_and_restore() {
    let f = Fixture::plain();
    git_in(&f.root, &["init", "--template=", "-b", "one", "nested"]);
    let nested = f.root.join("nested");
    f.write("nested/tracked", "base");
    git_in(&nested, &["add", "tracked"]);
    git_in(&nested, &["commit", "-m", "first"]);
    git_in(&nested, &["switch", "-c", "two"]);
    f.write("nested/tracked", "next");
    git_in(&nested, &["commit", "-am", "second"]);
    let activity = GitActivity {
        update: true,
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    git_in(&f.root, &["-C", "nested", "switch", "one"]);
    f.write("nested/untracked", "authored");
    let files = f.compare(&before, &f.capture(activity));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "nested/untracked");

    f.write("nested/tracked", "dirty");
    let activity = GitActivity {
        standalone: Some((GitAction::Restore, nested)),
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    git_in(&f.root, &["-C", "nested", "restore", "tracked"]);
    assert!(f.compare(&before, &f.capture(activity)).is_empty());
}

#[test]
fn plain_launch_excludes_its_only_linked_worktree_transition() {
    let f = Fixture::plain();
    let source = f._dir.path().join("outside");
    git_in(f._dir.path(), &["init", "--template=", "outside"]);
    fs::write(source.join("tracked"), "committed").unwrap();
    git_in(&source, &["add", "."]);
    git_in(&source, &["commit", "-m", "base"]);
    let activity = GitActivity {
        worktrees: true,
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    git_in(&source, &["worktree", "add", "--detach", "../repo/task"]);
    let added = f.capture(activity.clone());
    assert!(f.compare(&before, &added).is_empty());
    git_in(&source, &["worktree", "remove", "../repo/task"]);
    assert!(f.compare(&added, &f.capture(activity)).is_empty());
}

#[test]
fn shell_diff_survives_nested_checkout_replacement_but_undo_cannot_cross_it() {
    let f = Fixture::plain();
    for dir in ["removed", "replaced"] {
        git_in(&f.root, &["init", "--template=", dir]);
        f.write(&format!("{dir}/file"), "old");
    }
    let before = f.snapshot();
    for dir in ["removed", "replaced"] {
        fs::rename(f.root.join(dir), f._dir.path().join(dir)).unwrap();
    }
    git_in(&f.root, &["init", "--template=", "replaced"]);
    f.write("replaced/file", "different");
    f.write("neighbor", "authored");
    let evidence =
        GitWorkspace::compare(&f.root, &f.private, &before, &f.snapshot(), &f.store).unwrap();
    let record = f
        .store
        .record_captured(
            crate::ChangeMetadata {
                thread_id: "t1".into(),
                session_id: "s1".into(),
                turn_id: "turn".into(),
                call_id: "shell".into(),
                author: None,
                source_kind: crate::ChangeSourceKind::GitShell,
                workspace_root: f.root.clone(),
                created_at: 1,
                exit_code: Some(0),
                summary: None,
            },
            evidence,
            None,
        )
        .unwrap();
    assert_eq!(
        crate::compose_diff(&f.store, std::slice::from_ref(&record), &[])
            .unwrap()
            .len(),
        3
    );
    let undo = |path: &str| {
        f.store.mutate_workspace(
            crate::MutationDirection::Revert,
            std::slice::from_ref(&record.id),
            &[path.into()],
            "t1",
            "s1",
        )
    };
    for path in ["replaced/file", "removed/file"] {
        assert!(matches!(
            undo(path),
            Err(crate::ChangeHistoryError::DriftConflict { .. })
        ));
    }
    undo("neighbor").unwrap();
    assert!(!f.root.join("neighbor").exists());
    assert!(!f.root.join("removed").exists());
    assert_eq!(
        fs::read(f.root.join("replaced/file")).unwrap(),
        b"different"
    );
}

#[test]
fn nested_launch_respects_parent_rules_and_projects_git_transitions() {
    let mut f = Fixture::new();
    f.write(".gitignore", "/child/private\n");
    f.write(".ignore", "/child/cache\n");
    fs::create_dir(f.root.join("child")).unwrap();
    f.write("child/tracked", "base");
    f.write("tracked", "sibling");
    git_in(&f.root, &["add", "."]);
    git_in(&f.root, &["commit", "-m", "first"]);
    f.root = f.root.join("child");
    let activity = GitActivity {
        update: true,
        ..Default::default()
    };
    let before = f.capture(activity.clone());
    f.write("tracked", "next");
    git_in(&f.root, &["commit", "-am", "second"]);
    f.write("private", "hidden");
    f.write("cache", "hidden");
    f.write("real", "untracked");
    let after = GitWorkspace::snapshot(
        &f.root,
        &f.private,
        |p| !p.ends_with("private") && !p.ends_with("cache"),
        activity,
    )
    .unwrap();
    let files = f.compare(&before, &after);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].rel_path, "child/real");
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
        assert_ne!(before.tree, after.tree);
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

#[cfg(unix)]
#[test]
fn clean_walk_reuses_private_tree_but_restored_mtime_does_not_hide_an_edit() {
    use std::os::unix::fs::MetadataExt;

    let f = Fixture::new();
    f.write("same", "before");
    let before = f.snapshot();
    let index = f.private.join("index.git/index");
    // Keep the inode pinned to distinguish an atomic replacement.
    let handle = fs::File::open(&index).unwrap();
    assert_eq!(f.snapshot(), before);
    assert_eq!(
        handle.metadata().unwrap().ino(),
        fs::metadata(&index).unwrap().ino()
    );

    let path = f.root.join("same");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    f.write("same", "update");
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    let files = f.compare(&before, &f.snapshot());
    assert_eq!(files.len(), 1);
    assert_eq!(
        f.bytes(&files[0].before),
        FileSnapshot::Present(b"before".to_vec())
    );
    assert_eq!(
        f.bytes(&files[0].after),
        FileSnapshot::Present(b"update".to_vec())
    );
}

#[cfg(unix)]
#[test]
fn private_tree_and_diff_match_git_for_prefixes_links_and_type_changes() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    fs::create_dir(f.root.join("a")).unwrap();
    f.write("a/x", "first");
    f.write("a.b", "contents");
    f.write("a-b", "link");
    symlink("old-target", f.root.join("symlink")).unwrap();
    let reference = || {
        git_in(&f.root, &["add", "-A"]);
        git_in(&f.root, &["write-tree"])
    };
    let before = f.snapshot();
    assert_eq!(before.tree.to_string().as_bytes(), reference().trim_ascii());
    fs::remove_file(f.root.join("a/x")).unwrap();
    fs::remove_dir(f.root.join("a")).unwrap();
    f.write("a", "file");
    fs::remove_file(f.root.join("a-b")).unwrap();
    symlink("new-target", f.root.join("a-b")).unwrap();
    fs::set_permissions(f.root.join("a.b"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(f.root.join("symlink")).unwrap();
    f.write("symlink", "ordinary");
    let after = f.snapshot();
    assert_eq!(after.tree.to_string().as_bytes(), reference().trim_ascii());
    let files = f.compare(&before, &after);
    let expected = git_in(
        &f.root,
        &[
            "diff-tree",
            "-r",
            "--no-renames",
            "--name-only",
            "-z",
            &before.tree.to_string(),
            &after.tree.to_string(),
        ],
    );
    let names: Vec<_> = files
        .iter()
        .flat_map(|file| file.rel_path.bytes().chain([0]))
        .collect();
    assert_eq!(names, expected);
    git_in(
        &f.private.join("index.git"),
        &["fsck", "--strict", "--no-dangling"],
    );
}

#[test]
fn corrupt_pinned_blob_is_not_published() {
    let f = Fixture::new();
    f.write("file", "before");
    let before = f.snapshot();
    f.write("file", "after!");
    let after = f.snapshot();
    let repo = f.private.join("index.git");
    let object = |tree: &GitSnapshot| {
        let raw = git_in(&repo, &["rev-parse", &format!("{}:file", tree.tree)]);
        let id = std::str::from_utf8(raw.trim_ascii()).unwrap();
        repo.join("objects").join(&id[..2]).join(&id[2..])
    };
    fs::remove_file(object(&before)).unwrap();
    fs::copy(object(&after), object(&before)).unwrap();
    GitWorkspace::compare(&f.root, &f.private, &before, &after, &f.store)
        .expect_err("even a valid same-size object must match the pinned id");
}

#[cfg(unix)]
#[test]
fn refresh_removes_raw_index_names_and_rejects_corruption() {
    use std::os::unix::ffi::OsStrExt;

    let f = Fixture::new();
    let name = std::ffi::OsStr::from_bytes(b"raw-\n\xff");
    let private = f.private.join("index.git");
    f.write("keep", "before");
    let initial = f.snapshot();
    fs::write(f.root.join(name), "temporary").unwrap();
    f.snapshot();
    assert_eq!(
        git_in(&private, &["ls-files", "-z"]),
        b"keep\0raw-\n\xff\0".to_vec()
    );
    fs::remove_file(f.root.join(name)).unwrap();
    assert_eq!(f.snapshot(), initial);

    let index = private.join("index");
    let mut corrupted = fs::read(&index).unwrap();
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(&index, &corrupted).unwrap();
    fs::remove_file(f.root.join("keep")).unwrap();
    GitWorkspace::snapshot(&f.root, &f.private, |_| true, GitActivity::default())
        .expect_err("an unverified index cannot prove deletion");
    assert_eq!(fs::read(&index).unwrap(), corrupted);
}

#[test]
fn deep_siblings_share_rules_only_within_an_endpoint() {
    let f = Fixture::new();
    let parent = "a/b/c/d/e/f/g";
    fs::create_dir_all(f.root.join(parent)).unwrap();
    f.write(".ignore", "*.tmp\n!keep.tmp\n");
    f.write("a/.gitignore", "keep.tmp\n!hide.tmp\n");
    f.write("a/b/.ignore", "!near.tmp\n");
    for name in ["hide.tmp", "keep.tmp", "near.tmp"] {
        f.write(&format!("{parent}/{name}"), "before");
    }
    for i in 0..100 {
        f.write(&format!("{parent}/{i}.tmp"), "ignored");
    }
    let probes = std::cell::Cell::new(0);
    let before = GitWorkspace::snapshot(
        &f.root,
        &f.private,
        |path| {
            if path.ends_with(".ignore") || path.ends_with(".gitignore") {
                probes.set(probes.get() + 1);
            }
            path.extension().is_none_or(|ext| ext != "tmp")
                || path.ends_with("keep.tmp")
                || path.ends_with("near.tmp")
        },
        GitActivity::default(),
    )
    .unwrap();
    // Two rule probes per directory, plus the three admitted rule files.
    assert_eq!(probes.get(), 2 * 8 + 3);
    f.write("a/b/.ignore", "!near.tmp\n!hide.tmp\n");
    for name in ["hide.tmp", "keep.tmp", "near.tmp"] {
        f.write(&format!("{parent}/{name}"), "after");
    }
    let changes = f.compare(&before, &f.snapshot());
    let paths: Vec<_> = changes.iter().map(|file| file.rel_path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "a/b/.ignore",
            "a/b/c/d/e/f/g/keep.tmp",
            "a/b/c/d/e/f/g/near.tmp"
        ]
    );
}

#[test]
fn large_rule_pin_survives_later_index_refreshes() {
    let f = Fixture::new();
    f.write(".gitignore", format!("hidden\n#{}", "x".repeat(70_000)));
    f.write("hidden", "existing");
    f.write("removed", "old");
    let before = f.snapshot();
    assert!(matches!(before.rules, super::RulePin::Blob(_)));
    f.write(".gitignore", "");
    fs::remove_file(f.root.join("removed")).unwrap();
    let after = f.snapshot();
    assert!(matches!(after.rules, super::RulePin::Inline(_)));
    f.write("removed", "new");
    f.snapshot();
    let changes = f.compare(&before, &after);
    let paths: Vec<_> = changes.iter().map(|file| file.rel_path.as_str()).collect();
    assert_eq!(paths, [".gitignore", "removed"]);
    assert_eq!(
        f.bytes(&changes[1].before),
        FileSnapshot::Present(b"old".to_vec())
    );
    assert_eq!(changes[1].after, FileState::Missing);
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
