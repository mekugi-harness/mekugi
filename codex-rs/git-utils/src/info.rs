mod remotes;

pub use remotes::observe_git_remote_urls;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;
use std::path::PathBuf;

use futures::StreamExt;
use futures::stream;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use tokio::process::Command;
use tokio::time::Duration as TokioDuration;
use ts_rs::TS;

use crate::GitSha;
use crate::SanitizedGitUrl;
use crate::git_process::run_git_command_with_timeout_output;

/// Return `true` if the project folder specified by the `Config` is inside a
/// Git repository.
///
/// The check walks up the directory hierarchy looking for a `.git` file or
/// directory (note `.git` can be a file that contains a `gitdir` entry). This
/// approach does **not** require the `git` binary or the `git2` crate and is
/// therefore fairly lightweight.
///
/// Note that this does **not** detect *work‑trees* created with
/// `git worktree add` where the checkout lives outside the main repository
/// directory. If you need Codex to work from such a checkout simply pass the
/// `--allow-no-git-exec` CLI flag that disables the repo requirement.
pub fn get_git_repo_root(base_dir: &Path) -> Option<PathBuf> {
    let base = if base_dir.is_dir() {
        base_dir
    } else {
        base_dir.parent()?
    };
    find_ancestor_git_entry(base).map(|(repo_root, _)| repo_root)
}

/// Result of reading the current branch directly from a repository's `HEAD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveGitBranch {
    Branch(String),
    Detached,
    NotGit,
}

/// Read the checked-out Git branch for `base_dir` directly from `.git/HEAD`
/// without spawning `git`. Supports both regular repositories and linked
/// worktrees whose `.git` entry is a `gitdir:` file.
pub fn read_current_git_branch(base_dir: &Path) -> LiveGitBranch {
    let base = if base_dir.is_dir() {
        base_dir
    } else {
        let Some(parent) = base_dir.parent() else {
            return LiveGitBranch::NotGit;
        };
        if !parent.is_dir() {
            return LiveGitBranch::NotGit;
        }
        parent
    };
    let Some((repo_root, dot_git)) = find_ancestor_git_entry(base) else {
        return LiveGitBranch::NotGit;
    };
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let Ok(contents) = std::fs::read_to_string(&dot_git) else {
            return LiveGitBranch::NotGit;
        };
        let Some(raw) = contents
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("gitdir:"))
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            return LiveGitBranch::NotGit;
        };
        let path = PathBuf::from(raw);
        if path.is_absolute() {
            path
        } else {
            repo_root.join(path)
        }
    };
    let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) else {
        return LiveGitBranch::NotGit;
    };
    match head.trim().strip_prefix("ref: refs/heads/") {
        Some(branch) if !branch.is_empty() => LiveGitBranch::Branch(branch.to_string()),
        _ => LiveGitBranch::Detached,
    }
}

/// Timeout for git commands to prevent freezing on large repositories
const GIT_COMMAND_TIMEOUT: TokioDuration = TokioDuration::from_secs(5);
const DISABLED_HOOKS_PATH: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
const MAX_CONCURRENT_UNTRACKED_DIFFS: usize = 8;

#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, TS)]
pub struct GitInfo {
    /// Current commit hash (SHA)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<GitSha>,
    /// Current branch name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Repository URL (if available from remote)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository_url: Option<SanitizedGitUrl>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GitDiffToRemote {
    pub sha: GitSha,
    pub diff: String,
}

/// Return the sanitized URL for the `origin` remote, if available.
pub async fn get_git_origin_url(cwd: &Path) -> Option<SanitizedGitUrl> {
    let output = run_git_command_with_timeout(&["remote", "get-url", "origin"], cwd).await?;
    if !output.status.success() {
        return None;
    }

    let url = String::from_utf8(output.stdout).ok()?;
    SanitizedGitUrl::try_from(url.trim()).ok()
}

/// Collect git repository information from the given working directory using command-line git.
/// Returns None if no git repository is found or if git operations fail.
/// Uses timeouts to prevent freezing on large repositories.
/// All git commands (except the initial repo check) run in parallel for better performance.
pub async fn collect_git_info(cwd: &Path) -> Option<GitInfo> {
    // Check if we're in a git repository first
    let is_git_repo = run_git_command_with_timeout(&["rev-parse", "--git-dir"], cwd)
        .await?
        .status
        .success();

    if !is_git_repo {
        return None;
    }

    // Run all git info collection commands in parallel
    let (commit_result, branch_result, repository_url) = tokio::join!(
        run_git_command_with_timeout(&["rev-parse", "HEAD"], cwd),
        run_git_command_with_timeout(&["rev-parse", "--abbrev-ref", "HEAD"], cwd),
        get_git_origin_url(cwd)
    );

    let mut git_info = GitInfo {
        commit_hash: None,
        branch: None,
        repository_url,
    };

    // Process commit hash
    if let Some(output) = commit_result
        && output.status.success()
        && let Ok(hash) = String::from_utf8(output.stdout)
    {
        git_info.commit_hash = Some(GitSha::new(hash.trim()));
    }

    // Process branch name
    if let Some(output) = branch_result
        && output.status.success()
        && let Ok(branch) = String::from_utf8(output.stdout)
    {
        let branch = branch.trim();
        if branch != "HEAD" {
            git_info.branch = Some(branch.to_string());
        }
    }

    Some(git_info)
}

/// Return the current HEAD commit hash without checking whether `cwd` is in a git repo.
pub async fn get_head_commit_hash(cwd: &Path) -> Option<GitSha> {
    match get_head_state(cwd).await {
        GitHeadState::Commit(hash) => Some(hash),
        GitHeadState::Missing | GitHeadState::Unavailable => None,
    }
}

/// Distinguishes a missing HEAD reference from an unavailable Git lookup.
#[derive(Clone, Debug, PartialEq)]
pub enum GitHeadState {
    Commit(GitSha),
    Missing,
    Unavailable,
}

pub async fn get_head_state(cwd: &Path) -> GitHeadState {
    let Some(output) =
        run_git_command_with_timeout(&["rev-parse", "--verify", "--quiet", "HEAD"], cwd).await
    else {
        return GitHeadState::Unavailable;
    };
    if output.status.code() == Some(1) {
        return GitHeadState::Missing;
    }
    if output.status.success()
        && let Ok(stdout) = str::from_utf8(&output.stdout)
        && !stdout.trim().is_empty()
    {
        return GitHeadState::Commit(GitSha::new(stdout.trim()));
    }
    GitHeadState::Unavailable
}

/// A minimal commit summary entry used for pickers (subject + timestamp + sha).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitLogEntry {
    pub sha: String,
    /// Unix timestamp (seconds since epoch) of the commit time (committer time).
    pub timestamp: i64,
    /// Single-line subject of the commit message.
    pub subject: String,
}

/// Return the last `limit` commits reachable from HEAD for the current branch.
/// Each entry contains the SHA, commit timestamp (seconds), and subject line.
/// Returns an empty vector if not in a git repo or on error/timeout.
pub async fn recent_commits(cwd: &Path, limit: usize) -> Vec<CommitLogEntry> {
    // Ensure we're in a git repo first to avoid noisy errors.
    let Some(out) = run_git_command_with_timeout(&["rev-parse", "--git-dir"], cwd).await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let fmt = "%H%x1f%ct%x1f%s"; // <sha> <US> <commit_time> <US> <subject>
    let limit_arg = (limit > 0).then(|| limit.to_string());
    let mut args: Vec<String> = vec!["log".to_string()];
    if let Some(n) = &limit_arg {
        args.push("-n".to_string());
        args.push(n.clone());
    }
    args.push(format!("--pretty=format:{fmt}"));
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(log_out) = run_git_command_with_timeout(&arg_refs, cwd).await else {
        return Vec::new();
    };
    if !log_out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&log_out.stdout);
    let mut entries: Vec<CommitLogEntry> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\u{001f}');
        let sha = parts.next().unwrap_or("").trim();
        let ts_s = parts.next().unwrap_or("").trim();
        let subject = parts.next().unwrap_or("").trim();
        if sha.is_empty() || ts_s.is_empty() {
            continue;
        }
        let timestamp = ts_s.parse::<i64>().unwrap_or(0);
        entries.push(CommitLogEntry {
            sha: sha.to_string(),
            timestamp,
            subject: subject.to_string(),
        });
    }

    entries
}

/// Returns the closest git sha to HEAD that is on a remote as well as the diff to that sha.
pub async fn git_diff_to_remote(cwd: &Path) -> Option<GitDiffToRemote> {
    get_git_repo_root(cwd)?;

    let remotes = get_git_remotes(cwd).await?;
    let branches = branch_ancestry(cwd).await?;
    let base_sha = find_closest_sha(cwd, &branches, &remotes).await?;
    let diff = diff_against_sha(Path::new("git"), cwd, &base_sha).await?;

    Some(GitDiffToRemote {
        sha: base_sha,
        diff,
    })
}

/// Run a git command with a timeout to prevent blocking on large repositories
async fn run_git_command_with_timeout(args: &[&str], cwd: &Path) -> Option<std::process::Output> {
    // These callers only inspect repository metadata. Worktree workflows probe
    // once and pass their override directly to the lower-level runner.
    run_git_command_with_timeout_from(
        Path::new("git"),
        args,
        cwd,
        crate::FsmonitorOverride::Disabled,
    )
    .await
}

struct LocalFsmonitorProbeRunner<'a> {
    git: &'a Path,
    cwd: &'a Path,
}

impl crate::FsmonitorProbeRunner for LocalFsmonitorProbeRunner<'_> {
    async fn run_probe(&mut self, args: &[&str]) -> Option<Vec<u8>> {
        // Both probes are fast, bounded metadata queries that do not inspect the
        // worktree or index, so do not reduce the requested command's timeout.
        let mut command = Command::new(self.git);
        command
            .args(["-c", crate::SAFE_BARE_REPOSITORY_CONFIG])
            .args(args)
            .current_dir(self.cwd);
        match run_git_command_with_timeout_output(&mut command, GIT_COMMAND_TIMEOUT).await {
            Some(output) if output.status.success() => Some(output.stdout),
            _ => None,
        }
    }
}

pub(crate) async fn detect_local_fsmonitor_override(
    git: &Path,
    cwd: &Path,
) -> crate::FsmonitorOverride {
    let mut runner = LocalFsmonitorProbeRunner { git, cwd };
    crate::detect_fsmonitor_override(&mut runner).await
}

pub(crate) async fn run_git_command_with_timeout_from(
    git: &Path,
    args: &[impl AsRef<OsStr>],
    cwd: &Path,
    fsmonitor: crate::FsmonitorOverride,
) -> Option<std::process::Output> {
    let mut command = local_git_command(git, args, cwd, fsmonitor);
    run_git_command_with_timeout_output(&mut command, GIT_COMMAND_TIMEOUT).await
}

pub(crate) fn local_git_command(
    git: &Path,
    args: &[impl AsRef<OsStr>],
    cwd: &Path,
    fsmonitor: crate::FsmonitorOverride,
) -> Command {
    let mut command = Command::new(git);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", crate::SAFE_BARE_REPOSITORY_CONFIG])
        // Keep internal Git commands independent of repository-selected hooks
        // and fsmonitor helpers while preserving built-in fsmonitor acceleration.
        .args(["-c", &format!("core.hooksPath={DISABLED_HOOKS_PATH}")])
        .args(["-c", fsmonitor.git_config_arg()])
        .args(args)
        .current_dir(cwd);
    command
}

async fn get_git_remotes(cwd: &Path) -> Option<Vec<String>> {
    let output = run_git_command_with_timeout(&["remote"], cwd).await?;
    if !output.status.success() {
        return None;
    }
    let mut remotes: Vec<String> = String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .map(str::to_string)
        .collect();
    if let Some(pos) = remotes.iter().position(|r| r == "origin") {
        let origin = remotes.remove(pos);
        remotes.insert(0, origin);
    }
    Some(remotes)
}

/// Attempt to determine the repository's default branch name.
///
/// Preference order:
/// 1) The symbolic ref at `refs/remotes/<remote>/HEAD` for the first remote (origin prioritized)
/// 2) `git remote show <remote>` parsed for "HEAD branch: <name>"
/// 3) Local fallback to existing `main` or `master` if present
async fn get_default_branch(cwd: &Path) -> Option<String> {
    // Prefer the first remote (with origin prioritized)
    let remotes = get_git_remotes(cwd).await.unwrap_or_default();
    for remote in remotes {
        // Try symbolic-ref, which returns something like: refs/remotes/origin/main
        if let Some(symref_output) = run_git_command_with_timeout(
            &[
                "symbolic-ref",
                "--quiet",
                &format!("refs/remotes/{remote}/HEAD"),
            ],
            cwd,
        )
        .await
            && symref_output.status.success()
            && let Ok(sym) = String::from_utf8(symref_output.stdout)
        {
            let trimmed = sym.trim();
            if let Some(name) = trimmed.strip_prefix(&format!("refs/remotes/{remote}/")) {
                return Some(name.to_string());
            }
        }

        // Fall back to parsing `git remote show <remote>` output
        if let Some(show_output) =
            run_git_command_with_timeout(&["remote", "show", &remote], cwd).await
            && show_output.status.success()
            && let Ok(text) = String::from_utf8(show_output.stdout)
        {
            for line in text.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("HEAD branch:") {
                    let name = rest.trim();
                    if !name.is_empty() {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }

    // No remote-derived default; try common local defaults if they exist
    get_default_branch_local(cwd).await
}

/// Determine the repository's default branch name, if available.
///
/// Attempt to determine the repository's default branch name from local branches.
async fn get_default_branch_local(cwd: &Path) -> Option<String> {
    for candidate in ["main", "master"] {
        if let Some(verify) = run_git_command_with_timeout(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{candidate}"),
            ],
            cwd,
        )
        .await
            && verify.status.success()
        {
            return Some(candidate.to_string());
        }
    }

    None
}

/// Build an ancestry of branches starting at the current branch and ending at the
/// repository's default branch (if determinable)..
async fn branch_ancestry(cwd: &Path) -> Option<Vec<String>> {
    // Discover current branch (ignore detached HEAD by treating it as None)
    let current_branch = run_git_command_with_timeout(&["rev-parse", "--abbrev-ref", "HEAD"], cwd)
        .await
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout).ok()
            } else {
                None
            }
        })
        .map(|s| s.trim().to_string())
        .filter(|s| s != "HEAD");

    // Discover default branch
    let default_branch = get_default_branch(cwd).await;

    let mut ancestry: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(cb) = current_branch.clone() {
        seen.insert(cb.clone());
        ancestry.push(cb);
    }
    if let Some(db) = default_branch
        && !seen.contains(&db)
    {
        seen.insert(db.clone());
        ancestry.push(db);
    }

    // Expand candidates: include any remote branches that already contain HEAD.
    // This addresses cases where we're on a new local-only branch forked from a
    // remote branch that isn't the repository default. We prioritize remotes in
    // the order returned by get_git_remotes (origin first).
    let remotes = get_git_remotes(cwd).await.unwrap_or_default();
    for remote in remotes {
        if let Some(output) = run_git_command_with_timeout(
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "--contains=HEAD",
                &format!("refs/remotes/{remote}"),
            ],
            cwd,
        )
        .await
            && output.status.success()
            && let Ok(text) = String::from_utf8(output.stdout)
        {
            for line in text.lines() {
                let short = line.trim();
                // Expect format like: "origin/feature"; extract the branch path after "remote/"
                if let Some(stripped) = short.strip_prefix(&format!("{remote}/"))
                    && !stripped.is_empty()
                    && !seen.contains(stripped)
                {
                    seen.insert(stripped.to_string());
                    ancestry.push(stripped.to_string());
                }
            }
        }
    }

    // Ensure we return Some vector, even if empty, to allow caller logic to proceed
    Some(ancestry)
}

// Score the same remote commit that the diff will use. A local branch with the
// same name may already contain HEAD even when its remote is behind.
async fn branch_remote_and_distance(
    cwd: &Path,
    branch: &str,
    remotes: &[String],
    head: &GitSha,
) -> Option<(GitSha, usize)> {
    // The caller orders remotes with origin first.
    for remote in remotes {
        let remote_ref = format!("refs/remotes/{remote}/{branch}");
        let verify =
            run_git_command_with_timeout(&["rev-parse", "--verify", "--quiet", &remote_ref], cwd)
                .await?;
        if !verify.status.success() {
            continue;
        }
        let sha = String::from_utf8(verify.stdout).ok()?;
        let sha = sha.trim();
        if sha == head.0 {
            return Some((head.clone(), 0));
        }
        let count = run_git_command_with_timeout(
            &["rev-list", "--count", &format!("{sha}..{}", head.0)],
            cwd,
        )
        .await?;
        if !count.status.success() {
            return None;
        }
        let distance = String::from_utf8(count.stdout).ok()?.trim().parse().ok()?;
        return Some((GitSha::new(sha), distance));
    }
    None
}

// Finds the closest sha that exist on any of branches and also exists on any of the remotes.
async fn find_closest_sha(cwd: &Path, branches: &[String], remotes: &[String]) -> Option<GitSha> {
    let head = get_head_commit_hash(cwd).await?;
    let mut closest_sha: Option<(GitSha, usize)> = None;
    for branch in branches {
        let Some((remote_sha, distance)) =
            branch_remote_and_distance(cwd, branch, remotes, &head).await
        else {
            continue;
        };
        // A descendant also scores zero. Only the exact tip can end the search early.
        if remote_sha == head {
            return Some(remote_sha);
        }
        match &closest_sha {
            None => closest_sha = Some((remote_sha, distance)),
            Some((_, best_distance)) if distance < *best_distance => {
                closest_sha = Some((remote_sha, distance));
            }
            _ => {}
        }
    }
    closest_sha.map(|(sha, _)| sha)
}

async fn diff_against_sha(git: &Path, cwd: &Path, sha: &GitSha) -> Option<String> {
    let fsmonitor = detect_local_fsmonitor_override(git, cwd).await;
    let output = run_git_command_with_timeout_from(
        git,
        &["diff", "--no-textconv", "--no-ext-diff", &sha.0],
        cwd,
        fsmonitor,
    )
    .await?;
    // 0 is success and no diff.
    // 1 is success but there is a diff.
    let exit_ok = output.status.code().is_some_and(|c| c == 0 || c == 1);
    if !exit_ok {
        return None;
    }
    let mut diff = String::from_utf8(output.stdout).ok()?;

    if let Some(untracked_output) = run_git_command_with_timeout_from(
        git,
        &["ls-files", "--others", "--exclude-standard"],
        cwd,
        fsmonitor,
    )
    .await
        && untracked_output.status.success()
    {
        let untracked: Vec<String> = String::from_utf8(untracked_output.stdout)
            .ok()?
            .lines()
            .map(str::to_string)
            .filter(|s| !s.is_empty())
            .collect();

        if !untracked.is_empty() {
            // Use platform-appropriate null device and guard paths with `--`.
            let null_device: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
            let futures_iter = untracked.into_iter().map(|file| async move {
                let file_owned = file;
                let args_vec: Vec<&str> = vec![
                    "diff",
                    "--no-textconv",
                    "--no-ext-diff",
                    "--binary",
                    "--no-index",
                    // -- ensures that filenames that start with - are not treated as options.
                    "--",
                    null_device,
                    &file_owned,
                ];
                run_git_command_with_timeout_from(git, &args_vec, cwd, fsmonitor).await
            });
            // Keep earlier children reading and finishing while more paths remain.
            let results = stream::iter(futures_iter).buffered(MAX_CONCURRENT_UNTRACKED_DIFFS);
            futures::pin_mut!(results);
            while let Some(extra) = results.next().await {
                if let Some(extra) = extra
                    && extra.status.code().is_some_and(|c| c == 0 || c == 1)
                    && let Ok(s) = String::from_utf8(extra.stdout)
                {
                    diff.push_str(&s);
                }
            }
        }
    }

    Some(diff)
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod diff_tests;

fn find_ancestor_git_entry(base_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut dir = base_dir.to_path_buf();

    loop {
        let dot_git = dir.join(".git");
        if dot_git.exists() && (!dot_git.is_dir() || dot_git.join("HEAD").exists()) {
            return Some((dir, dot_git));
        }

        // Pop one component (go up one directory). `pop` returns false when
        // we have reached the filesystem root.
        if !dir.pop() {
            break;
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::process::Stdio;

    #[tokio::test]
    async fn git_metadata_commands_do_not_inherit_stdin() {
        const CHILD_ENV: &str = "CODEX_GIT_UTILS_STDIN_CHILD";

        if std::env::var_os(CHILD_ENV).is_some() {
            let temp_dir = tempfile::tempdir().expect("create temp dir");
            let status = Command::new("git")
                .args(["init", "-q"])
                .current_dir(temp_dir.path())
                .stdin(Stdio::null())
                .status()
                .await
                .expect("initialize test repository");
            assert!(status.success(), "initialize test repository");

            let git = Path::new("git");
            let mut runner = LocalFsmonitorProbeRunner {
                git,
                cwd: temp_dir.path(),
            };
            assert!(
                crate::FsmonitorProbeRunner::run_probe(&mut runner, &["cat-file", "--batch"])
                    .await
                    .is_some()
            );
            assert!(
                run_git_command_with_timeout_from(
                    git,
                    &["cat-file", "--batch"],
                    temp_dir.path(),
                    crate::FsmonitorOverride::Disabled,
                )
                .await
                .is_some()
            );
            return;
        }

        let mut child =
            Command::new(std::env::current_exe().expect("find current test executable"))
                .args(["git_metadata_commands_do_not_inherit_stdin", "--nocapture"])
                .env(CHILD_ENV, "1")
                .stdin(Stdio::piped())
                .spawn()
                .expect("spawn child test process");
        let stdin = child.stdin.take().expect("hold child stdin open");
        let status = child.wait().await.expect("wait for child test process");
        drop(stdin);

        assert!(status.success(), "child test process failed: {status}");
    }

    /// Metadata collection must sanitize credentials introduced by `insteadOf`.
    #[tokio::test]
    async fn git_metadata_collection_sanitizes_rewritten_remote_credentials() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let repo = temp_dir.path();

        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo)
            .status()
            .expect("initialize test repository");
        assert!(status.success(), "initialize test repository");

        let status = std::process::Command::new("git")
            .args([
                "config",
                "url.https://alice:secret-token@example.invalid/.insteadOf",
                "https://short.invalid/",
            ])
            .current_dir(repo)
            .status()
            .expect("configure credential-bearing remote rewrite");
        assert!(
            status.success(),
            "configure credential-bearing remote rewrite"
        );

        let status = std::process::Command::new("git")
            .args([
                "remote",
                "add",
                "origin",
                "https://short.invalid/org/repo.git",
            ])
            .current_dir(repo)
            .status()
            .expect("configure rewritten remote");
        assert!(status.success(), "configure rewritten remote");

        let git_info = collect_git_info(repo).await.expect("collect git info");
        let expected = SanitizedGitUrl::try_from("https://example.invalid/org/repo.git")
            .expect("parse expected remote URL");

        assert_eq!(git_info.repository_url, Some(expected));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fsmonitor_override_rejects_configured_helper() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let git = temp_dir.path().join("git");
        let log = temp_dir.path().join("git.log");
        codex_utils_cargo_bin::write_executable(
            &git,
            "#!/bin/sh\n\
             if [ \"$1\" = \"-c\" ] && [ \"$2\" = \"safe.bareRepository=explicit\" ]; then shift 2; fi\n\
             printf '%s\\n' \"$*\" >>\"$0.log\"\n\
             case \"$1\" in\n\
             config) printf '/tmp/fsmonitor-helper\\000' ;;\n\
             *) printf 'worktree output\\n' ;;\n\
             esac\n",
        )
        .expect("write fake Git");

        // The config response mirrors:
        // git -c core.fsmonitor=/tmp/fsmonitor-helper \
        //   config --null --get core.fsmonitor
        let fsmonitor = detect_local_fsmonitor_override(&git, temp_dir.path()).await;
        let output = run_git_command_with_timeout_from(
            &git,
            &["status", "--porcelain"],
            temp_dir.path(),
            fsmonitor,
        )
        .await
        .expect("run fake Git");

        assert_eq!(
            (output.status.code(), output.stdout),
            (Some(0), b"worktree output\n".to_vec())
        );
        let disabled_hooks = format!("core.hooksPath={DISABLED_HOOKS_PATH}");
        assert_eq!(
            std::fs::read_to_string(log)
                .expect("read fake Git log")
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>(),
            vec![
                "config --null --get core.fsmonitor".to_string(),
                "config --null --type=bool --fixed-value --get core.fsmonitor /tmp/fsmonitor-helper"
                    .to_string(),
                format!("-c {disabled_hooks} -c core.fsmonitor=false status --porcelain"),
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fsmonitor_override_uses_effective_layered_config_value() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let repo = temp_dir.path().join("repo");
        std::fs::create_dir(&repo).expect("create repository directory");
        let init_status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .expect("initialize test repository");
        assert_eq!(init_status.code(), Some(0), "initialize test repository");

        let git = temp_dir.path().join("git");
        let global_config = temp_dir.path().join("git.global");
        let log = temp_dir.path().join("git.log");
        codex_utils_cargo_bin::write_executable(
            &git,
            "#!/bin/sh\n\
             if [ \"$1\" = \"-c\" ] && [ \"$2\" = \"safe.bareRepository=explicit\" ]; then shift 2; fi\n\
             printf '%s\\n' \"$*\" >>\"$0.log\"\n\
             case \"$1\" in\n\
             config)\n\
               GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=\"$0.global\" exec git \"$@\"\n\
               ;;\n\
             version) printf 'feature: fsmonitor--daemon\\n' ;;\n\
             *) printf 'worktree output\\n' ;;\n\
             esac\n",
        )
        .expect("write layered-config Git");

        let global_status = std::process::Command::new("git")
            .args([
                "config",
                "--file",
                global_config.to_str().expect("global config path"),
                "core.fsmonitor",
                "/tmp/fsmonitor-helper",
            ])
            .status()
            .expect("write global fsmonitor helper");
        assert_eq!(
            global_status.code(),
            Some(0),
            "write global fsmonitor helper"
        );
        let local_status = std::process::Command::new("git")
            .args(["config", "core.fsmonitor", "true"])
            .current_dir(&repo)
            .status()
            .expect("write local built-in fsmonitor config");
        assert_eq!(
            local_status.code(),
            Some(0),
            "write local built-in fsmonitor config"
        );

        let fsmonitor = detect_local_fsmonitor_override(&git, repo.as_path()).await;
        let output = run_git_command_with_timeout_from(
            &git,
            &["status", "--porcelain"],
            repo.as_path(),
            fsmonitor,
        )
        .await
        .expect("run Git with layered config");
        assert_eq!(
            (output.status.code(), output.stdout),
            (Some(0), b"worktree output\n".to_vec())
        );

        let actual = std::fs::read_to_string(log).expect("read layered-config Git log");
        let disabled_hooks = format!("core.hooksPath={DISABLED_HOOKS_PATH}");
        assert_eq!(
            actual.lines().map(str::to_string).collect::<Vec<_>>(),
            vec![
                "config --null --get core.fsmonitor".to_string(),
                "version --build-options".to_string(),
                format!("-c {disabled_hooks} -c core.fsmonitor=true status --porcelain"),
            ]
        );
    }

    #[test]
    fn read_current_git_branch_handles_repo_worktree_detached_and_non_git() {
        let dir = tempfile::tempdir().expect("create temp dir");
        assert_eq!(read_current_git_branch(dir.path()), LiveGitBranch::NotGit);

        let repo = dir.path().join("repo");
        let nested = repo.join("sub/dir");
        std::fs::create_dir_all(&nested).expect("create nested dir");
        std::fs::create_dir_all(repo.join(".git/worktrees/feat")).expect("create git dir");
        std::fs::write(
            repo.join(".git/HEAD"),
            "ref: refs/heads/main
",
        )
        .expect("write HEAD");
        assert_eq!(
            read_current_git_branch(&nested),
            LiveGitBranch::Branch("main".to_string())
        );

        let wt = repo.join(".worktrees/feat");
        std::fs::create_dir_all(&wt).expect("create worktree dir");
        std::fs::write(
            wt.join(".git"),
            format!(
                "gitdir: {}
",
                repo.join(".git/worktrees/feat").display()
            ),
        )
        .expect("write worktree .git");
        std::fs::write(
            repo.join(".git/worktrees/feat/HEAD"),
            "ref: refs/heads/feat/branch-name
",
        )
        .expect("write worktree HEAD");
        assert_eq!(
            read_current_git_branch(&wt),
            LiveGitBranch::Branch("feat/branch-name".to_string())
        );

        std::fs::write(
            repo.join(".git/worktrees/feat/HEAD"),
            "0123456789abcdef0123456789abcdef01234567
",
        )
        .expect("write detached HEAD");
        assert_eq!(read_current_git_branch(&wt), LiveGitBranch::Detached);
    }
}
