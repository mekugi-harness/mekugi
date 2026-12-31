use super::DiffAttributeMatcher;
use pretty_assertions::assert_eq;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn non_git_directory_returns_none() {
    let dir = TempDir::new().expect("temp dir");
    assert!(DiffAttributeMatcher::open(dir.path()).is_none());
}

#[test]
fn matches_linguist_generated_and_mekugi_ignore_with_negations() {
    let dir = TempDir::new().expect("temp dir");
    gix::init(dir.path()).expect("init repo");

    fs::write(
        dir.path().join(".gitattributes"),
        concat!(
            "*.snap linguist-generated\n",
            "gen/** linguist-generated=true\n",
            "gen/keep.txt linguist-generated=false\n",
            "gen/also-keep.txt -linguist-generated\n",
            "noisy.json mekugi-ignore\n",
            "explicit-true.json mekugi-ignore=true\n",
            "explicit-false.json mekugi-ignore=false\n",
            "unset.json mekugi-ignore\n",
            "unset.json -mekugi-ignore\n",
        ),
    )
    .expect("write .gitattributes");

    let mut matcher = DiffAttributeMatcher::open(dir.path()).expect("open matcher");
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("foo.snap")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("src/bar.snap")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("gen/out.rs")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("gen/keep.txt")),
        false
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("gen/also-keep.txt")),
        false
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("noisy.json")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("explicit-true.json")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("explicit-false.json")),
        false
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("unset.json")),
        false
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("src/main.rs")),
        false
    );
}

#[test]
fn honors_nested_gitattributes_and_info_attributes_and_subdir_workspace() {
    let dir = TempDir::new().expect("temp dir");
    gix::init(dir.path()).expect("init repo");

    fs::create_dir_all(dir.path().join("sub/nested")).expect("create dirs");
    fs::write(
        dir.path().join(".gitattributes"),
        "sub/** linguist-generated\n",
    )
    .expect("write root .gitattributes");
    fs::write(
        dir.path().join("sub/nested/.gitattributes"),
        "handwritten.rs -linguist-generated\n",
    )
    .expect("write nested .gitattributes");
    fs::create_dir_all(dir.path().join(".git/info")).expect("create .git/info");
    fs::write(
        dir.path().join(".git/info/attributes"),
        "local.lock mekugi-ignore\nsub/force-visible.rs -linguist-generated\n",
    )
    .expect("write .git/info/attributes");

    // Open from a subdirectory workspace root to verify worktree-relative resolution.
    let mut matcher = DiffAttributeMatcher::open(&dir.path().join("sub")).expect("open matcher");
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("sub/gen.rs")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("sub/nested/handwritten.rs")),
        false
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("local.lock")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&dir.path().join("sub/force-visible.rs")),
        false
    );
}

#[test]
fn supports_linked_git_worktree() {
    let dir = TempDir::new().expect("temp dir");
    let main_repo = dir.path().join("main");
    let worktree = dir.path().join("wt");
    fs::create_dir_all(&main_repo).expect("create main");

    let run = |cwd: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run(&main_repo, &["init", "-q"]);
    run(&main_repo, &["config", "user.email", "test@example.com"]);
    run(&main_repo, &["config", "user.name", "Test"]);
    fs::write(
        main_repo.join(".gitattributes"),
        "*.gen.ts linguist-generated\n",
    )
    .expect("write .gitattributes");
    run(&main_repo, &["add", ".gitattributes"]);
    run(&main_repo, &["commit", "-q", "-m", "init"]);
    run(
        &main_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-branch",
            worktree.to_str().unwrap(),
        ],
    );

    let mut matcher = DiffAttributeMatcher::open(&worktree).expect("open worktree matcher");
    assert_eq!(
        matcher.is_generated_or_ignored(&worktree.join("api.gen.ts")),
        true
    );
    assert_eq!(
        matcher.is_generated_or_ignored(&worktree.join("api.ts")),
        false
    );
}
