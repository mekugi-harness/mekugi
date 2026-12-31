use super::refresh::HASH;
use gix_diff::tree::recorder::Change;
use gix_index::hash::ObjectId;
use gix_object::FindExt;
use gix_object::tree::EntryKind as GitKind;
use gix_object::tree::EntryMode;
use gix_odb::loose::Store;
use std::collections::BTreeSet;
use std::io;
use std::io::BufRead;
use std::io::Read;
use std::path::Path;

use super::GitSnapshot;
use super::RulePin;
use super::checked;
use super::invalid;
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
    rules: EvidenceExclusions,
    special_paths: BTreeSet<Vec<u8>>,
}

impl Endpoint {
    fn load(repo: &Path, root: &Path, pin: &RulePin) -> io::Result<Self> {
        let blob;
        let bytes = match pin {
            RulePin::Inline(bytes) => bytes,
            RulePin::Blob(id) => {
                blob = checked(private_git(repo).args(["cat-file", "blob", id]))?;
                &blob
            }
        };
        let (lines, special_paths) = serde_json::from_slice(bytes).map_err(io::Error::other)?;
        let rules = EvidenceExclusions::from_rules(root.to_owned(), lines)?;
        Ok(Self {
            rules,
            special_paths,
        })
    }
}

type Blob = (EntryMode, ObjectId);

// Checkout transitions are still reported by Git itself. Match its
// --raw header exactly, including type changes between files and links.
fn header(before: Option<Blob>, after: Option<Blob>) -> (String, String, String) {
    let status = match (before, after) {
        (None, _) => 'A',
        (_, None) => 'D',
        (Some((a, _)), Some((b, _))) if a.is_link() != b.is_link() => 'T',
        (Some(_), Some(_)) => 'M',
    };
    let fields = |blob: Option<Blob>| {
        let (mode, id) = blob
            .map(|(mode, id)| (mode.value(), id))
            .unwrap_or((0, ObjectId::null(HASH)));
        (format!("{mode:06o}"), id.to_string())
    };
    let (old_mode, old_id) = fields(before);
    let (mode, id) = fields(after);
    (
        format!(":{old_mode} {mode} {old_id} {id} {status}"),
        mode,
        id,
    )
}

pub(super) fn compare(
    root: &Path,
    private: &Path,
    before: &GitSnapshot,
    after: &GitSnapshot,
    store: &ChangeHistoryStore,
) -> io::Result<Vec<FileEvidence>> {
    if before.tree == after.tree {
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
    let objects = gix_odb::at(repo.join("objects"), HASH)?;
    let mut diff = gix_diff::tree::Recorder::default();
    gix_diff::tree(
        objects
            .find_tree_iter(&before.tree, &mut Vec::new())
            .map_err(io::Error::other)?,
        objects
            .find_tree_iter(&after.tree, &mut Vec::new())
            .map_err(io::Error::other)?,
        gix_diff::tree::State::default(),
        &objects,
        &mut diff,
    )
    .map_err(io::Error::other)?;
    let loose = Store::at(repo.join("objects"), HASH);
    let mut before = Endpoint::load(&repo, before.identity.rules_root(root), &before.rules)?;
    let mut after = Endpoint::load(&repo, after.identity.rules_root(root), &after.rules)?;
    let mut files = Vec::new();
    for change in diff.records {
        let (name, old, new) = match change {
            Change::Addition {
                entry_mode,
                oid,
                path,
                ..
            } => (path, None, Some((entry_mode, oid))),
            Change::Deletion {
                entry_mode,
                oid,
                path,
                ..
            } => (path, Some((entry_mode, oid)), None),
            Change::Modification {
                previous_entry_mode,
                previous_oid,
                entry_mode,
                oid,
                path,
            } => (
                path,
                Some((previous_entry_mode, previous_oid)),
                Some((entry_mode, oid)),
            ),
        };
        if old.or(new).is_some_and(|(mode, _)| mode.is_tree()) {
            continue;
        }
        let raw_path: &[u8] = &name;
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
        let (raw, mode, id) = header(old, new);
        if changes.matches(&path, &raw)
            || old_checkouts.matches_index(new_checkouts, &path, &mode, &id)
        {
            continue;
        }
        let before = stage(&loose, old, store)?;
        let after = stage(&loose, new, store)?;
        let rel_path = absolute
            .strip_prefix(workspace)
            .map_err(io::Error::other)?
            .to_str()
            .ok_or_else(|| invalid("change path cannot be represented as UTF-8"))?;
        files.push(FileEvidence {
            rel_path: rel_path.to_owned(),
            abs_path: absolute,
            moved_from: None,
            kind: FileChangeKind::from_endpoints(&before, &after),
            before,
            after,
            scope: ChangeScope::Workspace,
            coverage: CoverageStatus::Complete,
        });
    }
    // The native diff visits breadth first; preserve Git's raw path order.
    files.sort_unstable_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(files)
}

fn stage(objects: &Store, blob: Option<Blob>, store: &ChangeHistoryStore) -> io::Result<FileState> {
    let Some((mode, id)) = blob else {
        return Ok(FileState::Missing);
    };
    let entry = match mode.kind() {
        GitKind::Blob => EntryKind::GitRegular { executable: false },
        GitKind::BlobExecutable => EntryKind::GitRegular { executable: true },
        GitKind::Link => EntryKind::Symlink,
        GitKind::Commit | GitKind::Tree => {
            return Err(invalid("unexpected non-blob in private tree"));
        }
    };
    // The private store never packs. Stream even multi-GiB objects and
    // verify the loose header, size and object ID before committing bytes.
    let file = std::fs::File::open(objects.object_path(&id))?;
    let mut stream = io::BufReader::new(flate2::read::ZlibDecoder::new(file));
    let mut header = Vec::new();
    (&mut stream).take(32).read_until(0, &mut header)?;
    let size = header
        .strip_prefix(b"blob ")
        .and_then(|s| s.strip_suffix(&[0]))
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| invalid("invalid Git blob header"))?;
    let writer = store.blob_writer(entry).map_err(io::Error::other)?;
    let mut sink = gix_index::hash::io::Write::new(writer, HASH);
    sink.hash.update(&header);
    if io::copy(&mut stream, &mut sink)? != size
        || sink.hash.try_finalize().map_err(io::Error::other)? != id
    {
        return Err(invalid("private Git blob does not match the pinned tree"));
    }
    sink.inner.finish().map_err(io::Error::other)
}
