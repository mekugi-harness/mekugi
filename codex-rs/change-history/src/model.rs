use std::fs;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::identity::ChangeId;

pub(crate) const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Attribution owner for a captured change record.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChangeAuthor {
    /// Authored by a specific agent thread (gets its own stream, e.g. `amber1`).
    Agent { thread_id: String },
    /// No agent owns this change (for example, a manual `mchanges revert`).
    Unattributed,
}

impl ChangeAuthor {
    pub fn from_thread_id(thread_id: &str) -> Self {
        if thread_id.is_empty() {
            Self::Unattributed
        } else {
            Self::Agent {
                thread_id: thread_id.to_string(),
            }
        }
    }

    pub fn is_unattributed(&self) -> bool {
        matches!(self, Self::Unattributed)
    }
}

/// Filesystem scope classification for an observed file change.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeScope {
    /// Inside `workspace_root` / cwd.
    #[default]
    Workspace,
    /// Outside `workspace_root`, non-ephemeral (e.g. sibling repo, `~/.config`).
    External,
    /// Ephemeral temp or cache storage (`/tmp`, `/var/tmp`, `$TMPDIR`,
    /// `$SESSION_TMP`, the user cache directory).
    /// Retained for review, but omitted from default mchanges reads when the
    /// whole capture is temporary.
    Ephemeral,
}

impl ChangeScope {
    pub fn is_ephemeral(self) -> bool {
        matches!(self, Self::Ephemeral)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::External => "external",
            Self::Ephemeral => "ephemeral",
        }
    }
}

/// Classify an absolute path as `Workspace`, `External`, or `Ephemeral`.
///
/// `session_tmp` is always `Ephemeral`. Otherwise, paths inside `workspace_root`
/// are `Workspace` (even if `workspace_root` itself lives under `/tmp`), paths
/// under system temp roots outside `workspace_root` are `Ephemeral`, and all
/// other paths outside `workspace_root` are `External`.
pub fn classify_change_scope(
    abs_path: &Path,
    workspace_root: &Path,
    session_tmp: Option<&Path>,
) -> ChangeScope {
    let (norm_path, path_canonicalized) = canonical_or_lexical(abs_path);
    let lex_path = lexical_normalize(abs_path);
    if let Some(stmp) = session_tmp {
        let (norm_stmp, _) = canonical_or_lexical(stmp);
        if norm_path.starts_with(&norm_stmp)
            || (!path_canonicalized && lex_path.starts_with(lexical_normalize(stmp)))
        {
            return ChangeScope::Ephemeral;
        }
    }
    let (norm_ws, _) = canonical_or_lexical(workspace_root);
    if norm_path.starts_with(&norm_ws)
        || (!path_canonicalized && lex_path.starts_with(lexical_normalize(workspace_root)))
    {
        return ChangeScope::Workspace;
    }
    for root in ephemeral_temp_roots() {
        let (norm_root, _) = canonical_or_lexical(&root);
        if norm_path.starts_with(&norm_root)
            || (!path_canonicalized && lex_path.starts_with(lexical_normalize(&root)))
        {
            return ChangeScope::Ephemeral;
        }
    }
    ChangeScope::External
}

fn ephemeral_temp_roots() -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(4);
    if let Ok(session_tmp) = std::env::var("SESSION_TMP")
        && !session_tmp.is_empty()
    {
        roots.push(PathBuf::from(session_tmp));
    }
    if let Ok(tmpdir) = std::env::var("TMPDIR")
        && !tmpdir.is_empty()
    {
        roots.push(PathBuf::from(tmpdir));
    }
    roots.push(std::env::temp_dir());
    #[cfg(unix)]
    {
        roots.push(PathBuf::from("/tmp"));
        roots.push(PathBuf::from("/private/tmp"));
        roots.push(PathBuf::from("/var/tmp"));
        roots.extend(user_cache_dir());
    }
    roots
}

#[cfg(unix)]
fn user_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
        && dir.is_absolute()
    {
        return Some(dir);
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if !home.is_absolute() {
        return None;
    }
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        home.join(".cache")
    })
}

fn canonical_or_lexical(path: &Path) -> (PathBuf, bool) {
    if let Ok(canon) = fs::canonicalize(path) {
        return (canon, true);
    }
    if let Some(parent) = path.parent()
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = fs::canonicalize(parent)
    {
        return (canon_parent.join(name), true);
    }
    (lexical_normalize(path), false)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Provenance of a captured change record.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeSourceKind {
    /// One explicit agent filesystem operation.
    AgentFs,
    /// Working-tree changes during an agent shell invocation.
    GitShell,
    /// Captured from `mchanges revert`.
    MchangesRevert,
    /// Captured from `mchanges apply`.
    MchangesApply,
}

impl ChangeSourceKind {
    /// Short human-readable label for CLI listings and history output.
    pub fn label(self) -> &'static str {
        match self {
            Self::AgentFs => "agent_fs",
            Self::GitShell => "git_shell",
            Self::MchangesRevert => "mchanges_revert",
            Self::MchangesApply => "mchanges_apply",
        }
    }

    /// Stable saved-review source kind and its user-facing label, in that order.
    pub fn review_source(self) -> (&'static str, &'static str) {
        match self {
            Self::AgentFs => ("AgentFs", "fs"),
            Self::GitShell => ("GitShell", "Shell"),
            Self::MchangesRevert => ("MchangesRevert", "mchanges revert"),
            Self::MchangesApply => ("MchangesApply", "mchanges apply"),
        }
    }
}

/// Honesty marker for per-file baseline/snapshot coverage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CoverageStatus {
    Complete,
    Partial { reason: String },
    MissingBaseline { reason: String },
}

impl CoverageStatus {
    pub fn is_complete(&self) -> bool {
        matches!(self, Self::Complete)
    }

    /// Combine pre-edit and post-edit coverage honesty markers.
    pub fn merge(self, after: Self) -> Self {
        match (self, after) {
            (Self::Complete, Self::Complete) => Self::Complete,
            (Self::MissingBaseline { reason }, _) => Self::MissingBaseline { reason },
            (_, Self::MissingBaseline { reason }) => Self::Partial { reason },
            (Self::Partial { reason }, _) | (_, Self::Partial { reason }) => {
                Self::Partial { reason }
            }
        }
    }
}

/// Raw in-memory file bytes observed before or after an edit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileSnapshot {
    Missing,
    Present(Vec<u8>),
}

impl FileSnapshot {
    /// Number of leading bytes inspected for NUL bytes when classifying text vs. binary.
    pub const BINARY_SNIFF_LEN: usize = 8192;

    pub fn is_binary(bytes: &[u8]) -> bool {
        Self::decode_text(bytes).is_none()
    }

    /// Classify a leading file byte slice as binary using the same cutoff as Self::decode_text.
    ///
    /// When is_eof is false, a trailing incomplete multi-byte UTF-8 sequence at the end of
    /// prefix is tolerated because the caller only read a bounded prefix of a larger file.
    pub fn is_binary_prefix(prefix: &[u8], is_eof: bool) -> bool {
        let sample_len = prefix.len().min(Self::BINARY_SNIFF_LEN);
        if prefix[..sample_len].contains(&0) {
            return true;
        }
        match std::str::from_utf8(prefix) {
            Ok(_) => false,
            Err(err) => is_eof || err.error_len().is_some(),
        }
    }

    pub fn is_binary_snapshot(&self) -> bool {
        matches!(self, Self::Present(bytes) if Self::is_binary(bytes))
    }

    /// Decode file bytes using the same text/binary cutoff as durable evidence.
    pub fn decode_text(bytes: &[u8]) -> Option<&str> {
        let sample_len = bytes.len().min(Self::BINARY_SNIFF_LEN);
        if bytes[..sample_len].contains(&0) {
            return None;
        }
        std::str::from_utf8(bytes).ok()
    }
}

/// The filesystem entry and permissions that an endpoint observation can restore.
/// Git tracks only executability, while explicit filesystem calls retain the mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryKind {
    Regular { mode: u32 },
    GitRegular { executable: bool },
    Symlink,
    Directory { mode: u32 },
}

/// Durable content-addressed reference to a persisted file snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FileState {
    /// The entry was observed to be absent.
    Missing,
    /// This endpoint could not be observed.
    Unknown,
    /// Byte-only endpoint from a legacy capture.
    Present {
        blob_hash: String,
        byte_len: u64,
        is_binary: bool,
    },
    Entry {
        entry: EntryKind,
        blob_hash: String,
        byte_len: u64,
        is_binary: bool,
    },
}

impl FileState {
    pub(crate) fn is_regular(&self) -> bool {
        matches!(
            self,
            FileState::Present { .. }
                | FileState::Entry {
                    entry: EntryKind::Regular { .. } | EntryKind::GitRegular { .. },
                    ..
                }
        )
    }

    pub(crate) fn is_directory(&self) -> bool {
        matches!(self.entry_kind(), Some(EntryKind::Directory { .. }))
    }

    pub(crate) fn executable(&self) -> Option<bool> {
        match self.entry_kind()? {
            EntryKind::Regular { mode } => Some(mode & 0o100 != 0),
            EntryKind::GitRegular { executable } => Some(*executable),
            EntryKind::Symlink | EntryKind::Directory { .. } => None,
        }
    }

    pub(crate) fn mode(&self) -> Option<u32> {
        match self.entry_kind()? {
            EntryKind::Regular { mode } | EntryKind::Directory { mode } => Some(*mode),
            EntryKind::GitRegular { .. } | EntryKind::Symlink => None,
        }
    }

    pub(crate) fn with_mode(&self, kind: EntryKind) -> FileState {
        let Some((hash, byte_len, is_binary)) = self.blob() else {
            return self.clone();
        };
        FileState::Entry {
            entry: kind,
            blob_hash: hash.into(),
            byte_len,
            is_binary,
        }
    }

    // Carry mode information across transitions observed by different producers.
    // A Git edit controls executability, not the file's read and write bits.
    pub(crate) fn inherit_mode(&mut self, source: &FileState) {
        if !self.is_regular() || !source.is_regular() || self.mode().is_some() {
            return;
        }
        if let Some(mut inherited) = source.mode() {
            if let Some(exec) = self.executable()
                && (inherited & 0o100 != 0) != exec
            {
                if exec {
                    inherited |= 0o100 | ((inherited & 0o444) >> 2);
                } else {
                    inherited &= !0o111;
                }
            }
            *self = self.with_mode(EntryKind::Regular { mode: inherited });
        } else if matches!(self, FileState::Present { .. })
            && let Some(executable) = source.executable()
        {
            *self = self.with_mode(EntryKind::GitRegular { executable });
        }
    }

    /// Compare facts observable by both endpoint formats. An unknown endpoint
    /// does not establish continuity, including with another unknown endpoint.
    pub fn compatible(&self, right: &FileState) -> bool {
        if matches!(self, FileState::Unknown) || matches!(right, FileState::Unknown) {
            return false;
        }
        if self.is_regular() && right.is_regular() {
            self.content_hash() == right.content_hash()
                && self.mode().zip(right.mode()).is_none_or(|(a, b)| a == b)
                && self
                    .executable()
                    .zip(right.executable())
                    .is_none_or(|(a, b)| a == b)
        } else {
            self == right
        }
    }

    pub fn is_binary(&self) -> bool {
        self.blob().is_some_and(|(_, _, binary)| binary)
    }

    pub fn content_hash(&self) -> Option<&str> {
        self.blob().map(|(hash, _, _)| hash)
    }

    pub fn entry_kind(&self) -> Option<&EntryKind> {
        match self {
            Self::Entry { entry, .. } => Some(entry),
            Self::Missing | Self::Unknown | Self::Present { .. } => None,
        }
    }

    pub(crate) fn blob(&self) -> Option<(&str, u64, bool)> {
        match self {
            Self::Present {
                blob_hash,
                byte_len,
                is_binary,
            }
            | Self::Entry {
                blob_hash,
                byte_len,
                is_binary,
                ..
            } => Some((blob_hash, *byte_len, *is_binary)),
            Self::Missing | Self::Unknown => None,
        }
    }
}

/// High-level operation observed on a single path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileChangeKind {
    Add,
    Modify,
    Delete,
    Move { from: String },
}

impl FileChangeKind {
    /// Describe known additions and deletions without treating an unknown as absent.
    pub fn from_endpoints(before: &FileState, after: &FileState) -> Self {
        match (before, after) {
            (FileState::Missing, FileState::Present { .. } | FileState::Entry { .. }) => Self::Add,
            (FileState::Present { .. } | FileState::Entry { .. }, FileState::Missing) => {
                Self::Delete
            }
            _ => Self::Modify,
        }
    }
}

/// Input describing one observed per-file change to persist.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingFileChange {
    /// Display/filter path (workspace-relative with forward slashes when inside workspace).
    pub rel_path: String,
    /// Absolute filesystem path where the file was observed.
    pub abs_path: PathBuf,
    /// Optional previous relative path if this file was moved/renamed.
    pub moved_from: Option<String>,
    /// Pre-edit baseline bytes observed before the tool executed.
    pub before: FileSnapshot,
    /// Post-edit bytes observed after the tool executed.
    pub after: FileSnapshot,
    /// Coverage honesty marker for this file.
    pub coverage: CoverageStatus,
    /// Filesystem scope classification (`Workspace`, `External`, or `Ephemeral`).
    pub scope: ChangeScope,
}

/// Immutable persisted per-file change evidence inside a [`ChangeRecord`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileEvidence {
    pub rel_path: String,
    pub abs_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
    pub kind: FileChangeKind,
    pub before: FileState,
    pub after: FileState,
    pub coverage: CoverageStatus,
    #[serde(default)]
    pub scope: ChangeScope,
}

impl FileEvidence {
    pub fn is_binary(&self) -> bool {
        self.before.is_binary() || self.after.is_binary()
    }
}

/// Attribution and context metadata for a [`ChangeRecord`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChangeMetadata {
    pub thread_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<ChangeAuthor>,
    pub source_kind: ChangeSourceKind,
    pub workspace_root: PathBuf,
    /// Unix timestamp in seconds.
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl ChangeMetadata {
    /// Effective attribution owner, preserving compatibility with records written before `author`.
    pub fn effective_author(&self) -> ChangeAuthor {
        if let Some(author) = &self.author {
            return author.clone();
        }
        ChangeAuthor::from_thread_id(&self.thread_id)
    }

    pub fn is_unattributed(&self) -> bool {
        self.effective_author().is_unattributed()
    }
}

/// Observed operation endpoints ready for publication after the blobs are staged.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CapturedEvidence {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) shell_roots: std::collections::BTreeMap<PathBuf, ShellRoot>,
    #[serde(default)]
    pub(crate) checkouts: Option<std::collections::BTreeMap<PathBuf, CheckoutIdentity>>,
    pub files: Vec<FileEvidence>,
    pub incomplete: Option<String>,
    /// Eligible paths observed with identical before and after states (e.g. no-op `writeFile`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchanged: Vec<String>,
}

impl CapturedEvidence {
    /// Pin at observation, before the journal can defer publication.
    pub fn new(
        files: Vec<FileEvidence>,
        incomplete: Option<String>,
        unchanged: Vec<String>,
    ) -> Self {
        Self {
            shell_roots: Default::default(),
            checkouts: Some(CheckoutIdentity::capture(&files)),
            files,
            incomplete,
            unchanged,
        }
    }
}

/// A launch directory is a mutation boundary even without a Git marker.
/// Keep the enclosing checkout as an additional guard, not the scan root.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShellRoot {
    directory: FileIdentity,
    checkout: Option<(PathBuf, CheckoutIdentity)>,
}

impl ShellRoot {
    pub(crate) fn read(root: &Path) -> std::io::Result<Self> {
        if root.canonicalize()? != root {
            return Err(std::io::Error::other("shell directory has been redirected"));
        }
        let directory = FileIdentity::read(root)?;
        let mut checkout = None;
        for dir in root.ancestors() {
            match CheckoutIdentity::read(dir) {
                Ok(identity) => {
                    checkout = Some((dir.to_owned(), identity));
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(Self {
            directory,
            checkout,
        })
    }

    pub(crate) fn in_checkout(&self) -> bool {
        self.checkout.is_some()
    }

    pub(crate) fn rules_root<'a>(&'a self, root: &'a Path) -> &'a Path {
        self.checkout.as_ref().map_or(root, |(dir, _)| dir)
    }
}

/// Stable across branch changes, but not checkout removal and recreation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckoutIdentity {
    directory: FileIdentity,
    marker: FileIdentity,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    created: Option<std::time::SystemTime>,
    // A linked checkout's .git file can also be rewritten in place.
    modified: Option<std::time::SystemTime>,
}

impl FileIdentity {
    fn read(path: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path)?;
        Ok(Self {
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
            created: meta.created().ok(),
            modified: if meta.is_file() {
                Some(meta.modified()?)
            } else {
                None
            },
        })
    }
}

impl CheckoutIdentity {
    pub(crate) fn read(root: &Path) -> std::io::Result<Self> {
        Ok(Self {
            directory: FileIdentity::read(root)?,
            marker: FileIdentity::read(&root.join(".git"))?,
        })
    }

    pub(crate) fn capture(files: &[FileEvidence]) -> std::collections::BTreeMap<PathBuf, Self> {
        let mut roots = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for file in files {
            for dir in file.abs_path.ancestors().skip(1) {
                if !seen.insert(dir) {
                    break;
                }
                if let Ok(identity) = Self::read(dir) {
                    roots.insert(dir.to_owned(), identity);
                    break;
                }
            }
        }
        roots
    }
}

/// Immutable published record for a single captured change event.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub schema_version: u32,
    pub id: ChangeId,
    pub sequence: u64,
    /// Start of a real operation, when its producer observed dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    /// Unix milliseconds when the completed capture was published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at_ms: Option<i64>,
    pub metadata: ChangeMetadata,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shell_roots: std::collections::BTreeMap<PathBuf, ShellRoot>,
    /// None denotes legacy history without a verified checkout boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkouts: Option<std::collections::BTreeMap<PathBuf, CheckoutIdentity>>,
    pub files: Vec<FileEvidence>,
    /// The operation has effects for which a complete reversal cannot be offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<String>,
}

impl ChangeRecord {
    /// Directory additions and removals whose descendants belong to the same fs operation.
    pub fn tree_roots(&self) -> std::collections::HashSet<PathBuf> {
        if self.metadata.source_kind != ChangeSourceKind::AgentFs {
            return Default::default();
        }
        self.files
            .iter()
            .filter(|file| match file.kind {
                FileChangeKind::Add => file.after.is_directory(),
                FileChangeKind::Delete => file.before.is_directory(),
                FileChangeKind::Modify | FileChangeKind::Move { .. } => false,
            })
            .map(|file| file.abs_path.clone())
            .collect()
    }
}

/// Lightweight index entry stored in `index.json` for fast listing and lookup.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChangeIndexEntry {
    pub id: ChangeId,
    pub sequence: u64,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<ChangeAuthor>,
    pub call_id: String,
    pub source_kind: ChangeSourceKind,
    pub created_at: i64,
    pub exit_code: Option<i32>,
    pub file_paths: Vec<String>,
    pub has_incomplete_coverage: bool,
    /// True when every file in this record is `ChangeScope::Ephemeral` (e.g. `/tmp`).
    #[serde(default)]
    pub ephemeral_only: bool,
}

impl ChangeIndexEntry {
    pub fn effective_author(&self) -> ChangeAuthor {
        if let Some(author) = &self.author {
            return author.clone();
        }
        ChangeAuthor::from_thread_id(&self.thread_id)
    }

    pub fn is_unattributed(&self) -> bool {
        self.effective_author().is_unattributed()
    }
}
