//! Executor-local, private Git index for comparing two shell invocation endpoints.
//! The session owns the object database. Nothing updates refs, runs maintenance,
//! or prunes its immutable trees while shell invocations can still compare them.
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::fs::File;
use std::io;
use std::io::Seek;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

use crate::CapturedEvidence;
use crate::ChangeHistoryStore;
use crate::exclusions::EvidenceExclusions;
use crate::model::ShellRoot;

mod checkout;
mod compare;
mod refresh;

pub use checkout::GitAction;
pub use checkout::GitActivity;

// Private repositories are initialized with --object-format=sha1. Git
// resolves the empty tree even when it isn't present in the object store.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, PartialEq, Eq)]
enum RulePin {
    Inline(Vec<u8>),
    Blob(String),
}

/// One immutable private tree with eligibility rules and optional Git metadata.
#[derive(Debug, PartialEq, Eq)]
pub struct GitSnapshot {
    identity: ShellRoot,
    administration: BTreeSet<PathBuf>,
    nested: BTreeMap<PathBuf, ShellRoot>,
    tree: gix_index::hash::ObjectId,
    rules: RulePin,
    activity: GitActivity,
    checkouts: checkout::Checkouts,
}

#[cfg(test)]
mod git_tree_tests;

impl GitSnapshot {
    /// Reject replacement before refreshing the private index, not only
    /// when deciding whether to publish its contents.
    pub fn verify_root(&self, root: &Path) -> io::Result<()> {
        if self.identity != ShellRoot::read(root)? {
            return Err(invalid(
                "shell directory or checkout replaced during command",
            ));
        }
        Ok(())
    }

    /// Keep checkout-relative labels for display and path filters even
    /// when the private index covers just one nested directory.
    pub fn workspace_root<'a>(&'a self, launch: &'a Path) -> &'a Path {
        self.identity.rules_root(launch)
    }
}

pub struct GitWorkspace;

impl GitWorkspace {
    /// Pin the launch directory itself. Do not inventory Git administration
    /// data, the entire home or temp tree, or a filesystem root.
    pub fn discover(start: &Path, private_dirs: &[&Path]) -> io::Result<Option<PathBuf>> {
        let start = start.canonicalize()?;
        if start.parent().is_none()
            || start.iter().any(|part| part == ".git")
            || [
                env::home_dir(),
                Some(env::temp_dir()),
                #[cfg(unix)]
                Some(PathBuf::from("/tmp")),
                #[cfg(unix)]
                Some(PathBuf::from("/var/tmp")),
            ]
            .into_iter()
            .flatten()
            .filter_map(|path| path.canonicalize().ok())
            .any(|path| path.starts_with(&start))
        {
            return Ok(None);
        }
        for dir in private_dirs {
            // History can be created lazily under a symlinked CODEX_HOME.
            // Resolve the existing prefix before comparing either direction.
            let mut prefix = *dir;
            let resolved = loop {
                match prefix.canonicalize() {
                    Ok(path) => {
                        break path.join(dir.strip_prefix(prefix).map_err(io::Error::other)?);
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        prefix = prefix.parent().ok_or(err)?;
                    }
                    Err(err) => return Err(err),
                }
            };
            if resolved.starts_with(&start) || start.starts_with(&resolved) {
                return Ok(None);
            }
        }
        // A Git administration directory must contain HEAD. If we
        // cannot rule one out (including a failed probe), let Git decide.
        if start.ancestors().any(|dir| {
            !matches!(fs::symlink_metadata(dir.join("HEAD")), Err(err) if err.kind() == io::ErrorKind::NotFound)
        }) && inside_git_directory(&start)? {
            return Ok(None);
        }
        Ok(Some(start))
    }

    /// Refresh the private index and pin its tree and eligibility rules to this
    /// endpoint. An acquisition error never returns a usable endpoint.
    pub fn snapshot(
        root: &Path,
        private: &Path,
        readable: impl Fn(&Path) -> bool,
        activity: GitActivity,
    ) -> io::Result<GitSnapshot> {
        fs::create_dir_all(private)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(private.join("snapshot.lock"))?;
        lock.lock()?;
        let repo = private.join("index.git");
        if !repo.join("HEAD").try_exists()? {
            checked(
                git(private)
                    .args(["init", "--bare", "--template=", "--object-format=sha1"])
                    .arg(&repo),
            )?;
        }
        let identity = ShellRoot::read(root)?;
        let mut exclusions = EvidenceExclusions::new(identity.rules_root(root).to_owned());
        let mut index = refresh::Refresh::open(&repo)?;
        let mut special_paths = BTreeSet::new();
        let mut administration = BTreeSet::new();
        let mut nested = BTreeMap::new();
        let mut directories = Vec::new();
        if !exclusions.ignored_with(root, true, &readable)? {
            directories.push(root.to_owned());
        }
        while let Some(directory) = directories.pop() {
            require_read(&readable, &directory)?;
            // Inspect names first: bare stores must be recognized before
            // loading ignore rules. Never retain open directory handles.
            let mut entries = Vec::new();
            let mut has_git = false;
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                let name = entry.file_name();
                if name == ".git" {
                    has_git = true;
                } else {
                    entries.push((name, entry.file_type()?));
                }
            }
            // A case alias can still open the rules or HEAD on a
            // case-insensitive volume. Probe ambiguous names as before.
            let contains = |name: &str| {
                entries.iter().any(|(entry, _)| {
                    entry
                        .as_encoded_bytes()
                        .eq_ignore_ascii_case(name.as_bytes())
                })
            };
            if contains("HEAD") && inside_git_directory(&directory)? {
                administration.insert(
                    directory
                        .strip_prefix(root)
                        .map_err(io::Error::other)?
                        .to_owned(),
                );
                continue;
            }
            if has_git && directory != root {
                nested.insert(directory.clone(), ShellRoot::read(&directory)?);
            }
            if entries.is_empty() {
                continue;
            }
            let rules = exclusions.children(&directory, &readable, contains)?;
            for (name, ty) in entries {
                let absolute = directory.join(name);
                if rules.ignored(&absolute, ty.is_dir()) {
                    continue;
                }
                if ty.is_dir() {
                    directories.push(absolute);
                    continue;
                }
                require_read(&readable, &absolute)?;
                if ty.is_file() || ty.is_symlink() {
                    index.add(root, &absolute)?;
                } else {
                    // A socket, FIFO or device cannot establish absence.
                    let path = absolute.strip_prefix(root).map_err(io::Error::other)?;
                    special_paths.insert(path.as_os_str().as_encoded_bytes().to_vec());
                }
            }
        }
        let tree = index.finish(&repo)?;
        // Keep common pins local to the command. Bound retained memory
        // even for large ignore files or many special paths.
        let mut pin = tempfile::spooled_tempfile_in(64 * 1024, private);
        {
            let mut writer = io::BufWriter::new(&mut pin);
            serde_json::to_writer(&mut writer, &(exclusions.rules(), special_paths))
                .map_err(io::Error::other)?;
            writer.flush()?;
        }
        let rules = match pin.into_inner() {
            tempfile::SpooledData::InMemory(data) => RulePin::Inline(data.into_inner()),
            tempfile::SpooledData::OnDisk(mut file) => {
                file.rewind()?;
                RulePin::Blob(oid(&checked(
                    private_git(&repo)
                        .args(["hash-object", "-w", "--stdin", "--no-filters"])
                        .stdin(file),
                )?)?)
            }
        };
        let directories = identity
            .in_checkout()
            .then_some(root)
            .into_iter()
            .chain(nested.keys().map(PathBuf::as_path));
        let checkouts = checkout::Checkouts::capture(root, directories, &activity, &readable);
        Ok(GitSnapshot {
            identity,
            tree,
            rules,
            administration,
            nested,
            checkouts,
            activity,
        })
    }

    /// Stage changed bytes from the pinned trees, without re-reading the workspace.
    pub fn compare(
        root: &Path,
        private: &Path,
        before: &GitSnapshot,
        after: &GitSnapshot,
        store: &ChangeHistoryStore,
    ) -> io::Result<CapturedEvidence> {
        if before.identity != after.identity {
            return Err(invalid(
                "shell directory or checkout replaced during command",
            ));
        }
        let files = compare::compare(root, private, before, after, store)?;
        let mut evidence = CapturedEvidence::new(files, None, Vec::new());
        after.verify_root(root)?;
        // A moved checkout may no longer be visible at publication. Keep
        // the original boundary on just its files, not on sibling edits.
        if !before.nested.is_empty() {
            for file in &evidence.files {
                for dir in file.abs_path.ancestors().skip(1) {
                    if let Some(pin) = before.nested.get(dir) {
                        evidence
                            .shell_roots
                            .entry(dir.to_owned())
                            .or_insert_with(|| pin.clone());
                    }
                }
            }
        }
        evidence
            .shell_roots
            .insert(root.to_owned(), before.identity.clone());
        Ok(evidence)
    }
}

fn inside_git_directory(path: &Path) -> io::Result<bool> {
    let result = git(path)
        .args(["rev-parse", "--is-inside-git-dir"])
        .output()?;
    if result.status.success() {
        Ok(result.stdout == b"true\n")
    } else if result.stderr.starts_with(b"fatal: not a git repository") {
        Ok(false)
    } else {
        Err(git_error(&result))
    }
}

fn require_read(readable: &impl Fn(&Path) -> bool, path: &Path) -> io::Result<()> {
    if readable(path) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("no evidence read authority for {}", path.display()),
        ))
    }
}

fn git(cwd: &Path) -> Command {
    let mut command = Command::new("git");
    command.env_clear();
    if let Some(path) = env::var_os("PATH") {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    if let Some(system_root) = env::var_os("SystemRoot") {
        command.env("SystemRoot", system_root);
    }
    command
        .env("LC_ALL", "C")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .args(["-c", "core.fsmonitor=false"]);
    command
}

fn private_git(repo: &Path) -> Command {
    let mut cmd = git(repo);
    cmd.env("GIT_DIR", repo).args([
        "-c",
        "core.fileMode=true",
        "-c",
        "core.symlinks=true",
        "-c",
        "core.ignoreCase=false",
    ]);
    cmd
}

fn checked(command: &mut Command) -> io::Result<Vec<u8>> {
    let result = command.output()?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        Err(git_error(&result))
    }
}

fn git_error(result: &Output) -> io::Error {
    io::Error::other(format!(
        "Git {}: {}",
        result.status,
        String::from_utf8_lossy(&result.stderr).trim_end()
    ))
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

fn oid(bytes: &[u8]) -> io::Result<String> {
    let id = std::str::from_utf8(bytes)
        .map_err(io::Error::other)?
        .trim_end();
    if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid private Git object ID"));
    }
    Ok(id.to_owned())
}

fn path_from_git(raw: &[u8]) -> io::Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(OsStr::from_bytes(raw)))
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from(
            std::str::from_utf8(raw).map_err(io::Error::other)?,
        ))
    }
}
