//! Executor-local, private Git index for comparing two shell invocation endpoints.
//! The session owns the object database. Nothing updates refs, runs maintenance,
//! or prunes its immutable trees while shell invocations can still compare them.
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

use crate::ChangeHistoryStore;
use crate::FileEvidence;
use crate::exclusions::EvidenceExclusions;

mod checkout;
mod compare;

pub use checkout::GitAction;
pub use checkout::GitActivity;

/// One immutable private tree with eligibility rules and optional Git metadata.
#[derive(Debug, PartialEq, Eq)]
pub struct GitSnapshot {
    identity: crate::model::CheckoutIdentity,
    token: String,
    activity: GitActivity,
    checkouts: checkout::Checkouts,
}

#[cfg(test)]
mod git_tree_tests;

pub struct GitWorkspace;

impl GitWorkspace {
    /// Resolve the command's actual checkout. Never infer a whole home or filesystem root.
    pub fn discover(start: &Path) -> io::Result<Option<PathBuf>> {
        let start = start.canonicalize()?;
        let result = git(&start)
            .args(["rev-parse", "--show-toplevel"])
            .output()?;
        if !result.status.success() {
            let message = String::from_utf8_lossy(&result.stderr);
            if message.starts_with("fatal: not a git repository")
                || message.starts_with("fatal: this operation must be run in a work tree")
            {
                return Ok(None);
            }
            return Err(git_error(&result));
        }
        let path = result
            .stdout
            .strip_suffix(b"\n")
            .ok_or_else(|| invalid("missing Git root"))?;
        let top = path_from_git(path)?.canonicalize()?;
        if top != start
            && (top.parent().is_none()
                || env::home_dir()
                    .and_then(|home| home.canonicalize().ok())
                    .as_ref()
                    == Some(&top))
        {
            return Ok(None);
        }
        Ok(Some(top))
    }

    /// Refresh the private index and pin its tree and eligibility rules to this
    /// endpoint. An acquisition error never returns a usable endpoint.
    pub fn snapshot(
        root: &Path,
        private: &Path,
        readable: impl Fn(&Path) -> bool,
        activity: GitActivity,
    ) -> io::Result<GitSnapshot> {
        let identity = crate::model::CheckoutIdentity::read(root)?;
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
        let mut exclusions = EvidenceExclusions::new(vec![root.to_owned()]);
        let mut paths = BTreeSet::new();
        let mut special_paths = BTreeSet::new();
        let mut directories = vec![root.to_owned()];
        while let Some(directory) = directories.pop() {
            require_read(&readable, &directory)?;
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                if entry.file_name() == ".git" {
                    continue;
                }
                let absolute = entry.path();
                let ty = entry.file_type()?;
                if exclusions.ignored_with(&absolute, ty.is_dir(), &readable)? {
                    continue;
                }
                if ty.is_dir() {
                    directories.push(absolute);
                } else {
                    require_read(&readable, &absolute)?;
                    let path = absolute.strip_prefix(root).map_err(io::Error::other)?;
                    if ty.is_file() || ty.is_symlink() {
                        paths.insert(path.to_owned());
                    } else {
                        // Never open a socket, FIFO or device. Pin its name so a
                        // replacement cannot look like an addition or deletion.
                        special_paths.insert(path.as_os_str().as_encoded_bytes().to_vec());
                    }
                }
            }
        }

        // Explicit paths flatten nested checkouts and never import the user's
        // index, assume-unchanged bits, gitlinks, or Git-specific exclusions.
        let previous = checked(private_git(&repo).args(["ls-files", "-z"]))?;
        let mut removed = Vec::new();
        for name in previous.split(|&b| b == 0).filter(|name| !name.is_empty()) {
            if !paths.contains(&path_from_git(name)?) {
                removed.extend_from_slice(name);
                removed.push(0);
            }
        }
        if !removed.is_empty() {
            checked(
                private_git(&repo)
                    .env("GIT_WORK_TREE", root)
                    .current_dir(root)
                    .args(["update-index", "--force-remove", "-z", "--stdin"])
                    .stdin(input(private, |w| w.write_all(&removed))?),
            )?;
        }
        if !paths.is_empty() {
            // Resolve *all* attributes from an empty tree, not the real
            // worktree or index. Conversion or reading excluded attribute
            // files would both violate raw-byte evidence.
            let empty = oid(&checked(private_git(&repo).arg("mktree"))?)?;
            let listed = input(private, |w| {
                for path in paths {
                    w.write_all(path.as_os_str().as_encoded_bytes())?;
                    w.write_all(&[0])?;
                }
                Ok(())
            })?;
            checked(
                private_git(&repo)
                    .current_dir(root)
                    .env("GIT_WORK_TREE", root)
                    .arg(format!("--attr-source={empty}"))
                    .args(["update-index", "--add", "--replace", "-z", "--stdin"])
                    .stdin(listed),
            )?;
        }
        let tree = oid(&checked(private_git(&repo).arg("write-tree"))?)?;
        let rules = input(private, |w| {
            serde_json::to_writer(w, &(exclusions.rules(), special_paths)).map_err(io::Error::other)
        })?;
        let rules = oid(&checked(
            private_git(&repo)
                .args(["hash-object", "-w", "--stdin", "--no-filters"])
                .stdin(rules),
        )?)?;
        Ok(GitSnapshot {
            identity,
            token: format!("{tree}:{rules}"),
            checkouts: checkout::Checkouts::capture(root, &activity, &readable),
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
    ) -> io::Result<Vec<FileEvidence>> {
        if before.identity != after.identity
            || after.identity != crate::model::CheckoutIdentity::read(root)?
        {
            return Err(invalid("checkout replaced during command"));
        }
        compare::compare(root, private, before, after, store)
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

fn input(
    private: &Path,
    write: impl FnOnce(&mut io::BufWriter<&mut File>) -> io::Result<()>,
) -> io::Result<File> {
    let mut file = tempfile::tempfile_in(private)?;
    {
        let mut writer = io::BufWriter::new(&mut file);
        write(&mut writer)?;
        writer.flush()?;
    }
    file.rewind()?;
    Ok(file)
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
