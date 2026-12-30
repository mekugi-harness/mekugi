use std::collections::BTreeSet;
use std::io;
use std::io::BufRead;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use super::GitSnapshot;
use super::checked;
use super::git_error;
use super::input;
use super::invalid;
use super::oid;
use super::path_from_git;
use super::private_git;
use crate::ChangeHistoryStore;
use crate::ChangeScope;
use crate::CoverageStatus;
use crate::EntryKind;
use crate::FileChangeKind;
use crate::FileEvidence;
use crate::FileState;
use crate::exclusions::EvidenceExclusions;

struct Endpoint {
    tree: String,
    rules: EvidenceExclusions,
    special_paths: BTreeSet<Vec<u8>>,
}

impl Endpoint {
    fn load(repo: &Path, root: &Path, token: &str) -> io::Result<Self> {
        let (tree, rules) = token
            .split_once(':')
            .ok_or_else(|| invalid("invalid Git snapshot token"))?;
        let tree = oid(tree.as_bytes())?;
        let rules = oid(rules.as_bytes())?;
        let bytes = checked(private_git(repo).args(["cat-file", "blob", &rules]))?;
        let (lines, special_paths) = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        let rules = EvidenceExclusions::from_rules(vec![root.to_owned()], lines)?;
        Ok(Self {
            tree,
            rules,
            special_paths,
        })
    }
}

struct Transition<'a> {
    path: PathBuf,
    before: Option<Blob<'a>>,
    after: Option<Blob<'a>>,
}

struct Blob<'a> {
    id: &'a str,
    entry: EntryKind,
}

impl<'a> Blob<'a> {
    fn parse(mode: &str, id: &'a str) -> io::Result<Option<Self>> {
        let entry = match mode {
            "000000" => return Ok(None),
            "100644" => EntryKind::GitRegular { executable: false },
            "100755" => EntryKind::GitRegular { executable: true },
            "120000" => EntryKind::Symlink,
            _ => return Err(invalid(format!("unsupported Git entry mode: {mode}"))),
        };
        Ok(Some(Self { id, entry }))
    }
}

pub(super) fn compare(
    root: &Path,
    private: &Path,
    before: &GitSnapshot,
    after: &GitSnapshot,
    store: &ChangeHistoryStore,
) -> io::Result<Vec<FileEvidence>> {
    if before.token == after.token {
        return Ok(Vec::new());
    }
    let repo = private.join("index.git");
    let workspace = before.workspace_root(root);
    let excluded = |path: &Path| {
        (!before.administration.is_empty() || !after.administration.is_empty())
            && path.ancestors().any(|dir| {
                before.administration.contains(dir) || after.administration.contains(dir)
            })
    };
    let old_checkouts = &before.checkouts;
    let new_checkouts = &after.checkouts;
    let changes = old_checkouts.changes(new_checkouts, root, &before.activity);
    let mut before = Endpoint::load(&repo, before.identity.rules_root(root), &before.token)?;
    let mut after = Endpoint::load(&repo, after.identity.rules_root(root), &after.token)?;
    let diff = checked(private_git(&repo).args([
        "diff-tree",
        "-r",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        &before.tree,
        &after.tree,
        "--",
    ]))?;
    let mut fields = diff.split(|&b| b == 0);
    let mut transitions = Vec::new();
    while let Some(raw) = fields.next().filter(|field| !field.is_empty()) {
        let raw = std::str::from_utf8(raw).map_err(io::Error::other)?;
        let mut meta = raw
            .strip_prefix(':')
            .ok_or_else(|| invalid("invalid raw diff header"))?
            .split(' ');
        let (Some(old_mode), Some(new_mode), Some(old_oid), Some(new_oid), Some(_status), None) = (
            meta.next(),
            meta.next(),
            meta.next(),
            meta.next(),
            meta.next(),
            meta.next(),
        ) else {
            return Err(invalid("invalid raw diff fields"));
        };
        let raw_path = fields
            .next()
            .ok_or_else(|| invalid("missing raw diff path"))?;
        let path = path_from_git(raw_path)?;
        if excluded(&path) {
            continue;
        }
        let absolute = root.join(&path);
        // A missing entry in an excluded tree is not evidence of physical absence.
        if before.rules.ignored(&absolute, false)? || after.rules.ignored(&absolute, false)? {
            continue;
        }
        if before.special_paths.contains(raw_path) || after.special_paths.contains(raw_path) {
            return Err(invalid(format!(
                "cannot capture replacement involving a special file: {}",
                absolute.display()
            )));
        }
        if changes.matches(&path, raw)
            || old_checkouts.matches_index(new_checkouts, &path, new_mode, new_oid)
        {
            continue;
        }
        transitions.push(Transition {
            path,
            before: Blob::parse(old_mode, old_oid)?,
            after: Blob::parse(new_mode, new_oid)?,
        });
    }
    if transitions.is_empty() {
        return Ok(Vec::new());
    }

    // One Git process streams all blobs, including multi-GiB binaries, with a
    // batch input independent of its stdout. A staging failure must also reap it.
    let queries = input(private, |w| {
        for transition in &transitions {
            for blob in [&transition.before, &transition.after]
                .into_iter()
                .flatten()
            {
                writeln!(w, "{}", blob.id)?;
            }
        }
        Ok(())
    })?;
    let mut child = private_git(&repo)
        .args(["cat-file", "--batch"])
        .stdin(queries)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let files = (|| {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| invalid("missing cat-file stdout"))?;
        let mut stream = io::BufReader::new(stdout);
        transitions
            .into_iter()
            .map(|transition| {
                let before = stage(&mut stream, transition.before, store)?;
                let after = stage(&mut stream, transition.after, store)?;
                let abs_path = root.join(&transition.path);
                let rel_path = abs_path
                    .strip_prefix(workspace)
                    .map_err(io::Error::other)?
                    .to_str()
                    .ok_or_else(|| invalid("change path cannot be represented as UTF-8"))?;
                Ok(FileEvidence {
                    rel_path: rel_path.to_owned(),
                    abs_path,
                    moved_from: None,
                    kind: FileChangeKind::from_endpoints(&before, &after),
                    before,
                    after,
                    scope: ChangeScope::Workspace,
                    coverage: CoverageStatus::Complete,
                })
            })
            .collect::<io::Result<Vec<_>>>()
    })();
    if files.is_err() {
        let _ = child.kill();
    }
    let result = child.wait_with_output()?;
    let files = files?;
    if !result.status.success() {
        return Err(git_error(&result));
    }
    Ok(files)
}

fn stage(
    stream: &mut impl BufRead,
    blob: Option<Blob<'_>>,
    store: &ChangeHistoryStore,
) -> io::Result<FileState> {
    let Some(blob) = blob else {
        return Ok(FileState::Missing);
    };
    let mut header = String::new();
    stream.read_line(&mut header)?;
    let mut fields = header.trim_end().split(' ');
    if fields.next() != Some(blob.id) || fields.next() != Some("blob") {
        return Err(invalid("missing or invalid pinned blob"));
    }
    let size = fields
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| invalid("invalid Git blob size"))?;
    let mut bytes = stream.take(size);
    let state = store
        .stage_blob(&mut bytes, blob.entry)
        .map_err(io::Error::other)?;
    if bytes.limit() != 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated Git blob",
        ));
    }
    let mut terminator = [0];
    stream.read_exact(&mut terminator)?;
    if terminator != *b"\n" {
        return Err(invalid("invalid Git batch terminator"));
    }
    Ok(state)
}
