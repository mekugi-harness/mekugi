//! Shared pre-write baseline state, path normalization, scope classification,
//! and `ChangeHistoryStore` persistence across Linux and macOS observers.

use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::io::ErrorKind;
use std::io::Read as _;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use codex_change_history::ChangeHistoryError;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeMetadata;
use codex_change_history::ChangeRecord;
use codex_change_history::ChangeSourceKind;
use codex_change_history::CoverageStatus;
use codex_change_history::FileSnapshot;
use codex_change_history::PathEffect;
use codex_change_history::PathEffectAction;
use codex_change_history::PathEffectKind;
use codex_change_history::PendingFileChange;
use codex_change_history::classify_change_scope;

use crate::active_writers::WriterKey;
use crate::active_writers::finish_call;
use crate::active_writers::register_write;

/// Maximum inline file bytes read per file snapshot (8 MiB, matching change-evidence.md).
const MAX_CAPTURE_FILE_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) type ReadPolicyFn = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

#[derive(Clone)]
enum ObservedSnapshot {
    /// Path did not exist on disk.
    Missing,
    /// Regular text file whose bytes were captured within the size cap.
    Text(Arc<FileSnapshot>),
    /// Regular file classified as binary (even if larger than the capture limit).
    Binary,
    Directory,
    /// Verified regular file whose content was not captured.
    UncapturedFile,
    /// Other non-regular file (symlink, FIFO, socket, or device node).
    NonRegular,
    /// Regular text file (or unknown error) whose bytes could not be captured cleanly.
    Unavailable,
}

impl ObservedSnapshot {
    fn is_ignored_file_kind(&self) -> bool {
        matches!(self, Self::Binary | Self::Directory | Self::NonRegular)
    }

    fn into_file_snapshot(self) -> FileSnapshot {
        match self {
            Self::Text(snap) => Arc::unwrap_or_clone(snap),
            Self::Missing | Self::UncapturedFile | Self::Unavailable => FileSnapshot::Missing,
            Self::Binary | Self::Directory | Self::NonRegular => unreachable!(),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum PathOperation {
    /// Write through the final component (including symlinks).
    Write,
    /// Change the directory entry itself without following the final symlink.
    FileEntry,
    DirectoryEntry,
    Rename,
}

struct ObservedFile {
    before: ObservedSnapshot,
    directory_entry: bool,
    renamed: bool,
    coverage: CoverageStatus,
    keys: Vec<WriterKey>,
    provenance: WriteProvenance,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteProvenance {
    Authored,
    VcsDiagnostic,
    Mixed,
}

/// Mutable per-command write observation state shared between the OS supervisor
/// thread and final settlement.
pub(crate) struct ObservationState {
    #[cfg(target_os = "linux")]
    pub(crate) sandbox_launcher: Option<crate::linux::SandboxLauncher>,
    call_id: String,
    ignored_root: PathBuf,
    workspace_root: Option<PathBuf>,
    ignored_cache_roots: Vec<PathBuf>,
    can_read: ReadPolicyFn,
    baselines: BTreeMap<PathBuf, ObservedFile>,
    count_gaps: BTreeSet<PathBuf>,
    partial_reasons: Vec<String>,
}

impl ObservationState {
    #[cfg(test)]
    pub(crate) fn new(call_id: String, ignored_root: PathBuf, can_read: ReadPolicyFn) -> Self {
        Self::new_with_workspace(call_id, ignored_root, None, can_read)
    }

    pub(crate) fn new_with_workspace(
        call_id: String,
        ignored_root: PathBuf,
        workspace_root: Option<PathBuf>,
        can_read: ReadPolicyFn,
    ) -> Self {
        Self::new_with_roots(
            call_id,
            ignored_root,
            workspace_root,
            default_ignored_cache_roots(),
            can_read,
        )
    }

    pub(crate) fn new_with_roots(
        call_id: String,
        ignored_root: PathBuf,
        workspace_root: Option<PathBuf>,
        ignored_cache_roots: Vec<PathBuf>,
        can_read: ReadPolicyFn,
    ) -> Self {
        let ignored_root = resolve_canonical_path(&ignored_root);
        let workspace_root = workspace_root.map(|ws| resolve_canonical_path(&ws));
        let mut expanded = Vec::with_capacity(ignored_cache_roots.len() * 2);
        for root in ignored_cache_roots {
            if root.as_os_str().is_empty() {
                continue;
            }
            let canonical = resolve_canonical_path(&root);
            if !expanded.contains(&root) {
                expanded.push(root);
            }
            if !expanded.contains(&canonical) {
                expanded.push(canonical);
            }
        }
        Self {
            #[cfg(target_os = "linux")]
            sandbox_launcher: None,
            call_id,
            ignored_root,
            workspace_root,
            ignored_cache_roots: expanded,
            can_read,
            baselines: BTreeMap::new(),
            count_gaps: BTreeSet::new(),
            partial_reasons: Vec::new(),
        }
    }

    /// Lazily snapshot pre-write bytes the first time this command touches `path`.
    #[cfg(test)]
    pub(crate) fn record_pre_write(&mut self, raw_path: &Path) {
        self.record_pre_write_with_provenance(raw_path, PathOperation::Write, false);
    }

    /// Lazily snapshot pre-write bytes, tracking whether the writing subprocess
    /// is a VCS-diagnostic git operation (e.g. `git restore`/`git checkout`).
    pub(crate) fn record_pre_write_with_provenance(
        &mut self,
        raw_path: &Path,
        op: PathOperation,
        is_vcs_diagnostic: bool,
    ) {
        if is_always_ignored_path(raw_path, &self.ignored_root) {
            if op != PathOperation::Write {
                self.count_gaps.insert(raw_path.to_owned());
            }
            return;
        }
        let path = match (op, raw_path.parent(), raw_path.file_name()) {
            (PathOperation::Write, _, _) => resolve_canonical_path(raw_path),
            (_, Some(parent), Some(name)) => resolve_canonical_path(parent).join(name),
            _ => resolve_canonical_path(raw_path),
        };
        if self.should_ignore(&path) || !(self.can_read)(&path) {
            self.count_gaps.insert(path);
            return;
        }
        let directory_entry = matches!(op, PathOperation::DirectoryEntry | PathOperation::Rename);
        // Renaming can relocate unobserved descendants in a single syscall.
        if op == PathOperation::Rename && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            self.count_gaps.insert(path.clone());
        }
        let provenance = if is_vcs_diagnostic {
            WriteProvenance::VcsDiagnostic
        } else {
            WriteProvenance::Authored
        };
        if let Some(existing) = self.baselines.get_mut(&path) {
            if op == PathOperation::DirectoryEntry && existing.renamed {
                self.count_gaps.insert(path.clone());
            }
            existing.directory_entry |= directory_entry;
            existing.renamed |= op == PathOperation::Rename;
            if existing.provenance != provenance {
                existing.provenance = WriteProvenance::Mixed;
            }
            return;
        }
        let (snapshot, mut coverage) = read_bounded_snapshot(&path, /*capture_content*/ true);
        let keys = if matches!(snapshot, ObservedSnapshot::NonRegular) {
            Vec::new()
        } else {
            let keys = WriterKey::keys_for_path(&path);
            if register_write(&self.call_id, &keys) {
                coverage = coverage.merge(CoverageStatus::Partial {
                    reason: "concurrent write to same file".to_string(),
                });
            }
            keys
        };
        self.baselines.insert(
            path,
            ObservedFile {
                before: snapshot,
                directory_entry,
                renamed: op == PathOperation::Rename,
                coverage,
                keys,
                provenance,
            },
        );
    }

    /// Record an explicit honesty marker (e.g., macOS SIP-protected binary executed).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn record_partial_reason(&mut self, reason: String) {
        if !self.partial_reasons.contains(&reason) {
            self.partial_reasons.push(reason);
        }
    }

    /// Release any held active-writer registrations without persisting.
    pub(crate) fn release_active_writers(&mut self) {
        let baselines = std::mem::take(&mut self.baselines);
        self.partial_reasons.clear();
        self.count_gaps.clear();
        let keys = Self::collect_keys(&baselines);
        if !keys.is_empty() {
            let _ = finish_call(&self.call_id, &keys);
        }
    }

    fn collect_keys(baselines: &BTreeMap<PathBuf, ObservedFile>) -> Vec<WriterKey> {
        baselines
            .values()
            .flat_map(|obs| obs.keys.iter().cloned())
            .collect()
    }

    /// Observe post-execution bytes for all touched paths and persist durable
    /// evidence into `ChangeHistoryStore`.
    pub(crate) fn finalize_and_persist(
        &mut self,
        store_dir: &Path,
        workspace_root: &Path,
        session_tmp: Option<&Path>,
        metadata: ChangeMetadata,
    ) -> Result<Option<ChangeRecord>, ChangeHistoryError> {
        let baselines = std::mem::take(&mut self.baselines);
        let partial_reasons = std::mem::take(&mut self.partial_reasons);
        let keys = Self::collect_keys(&baselines);
        let conflicted = finish_call(&self.call_id, &keys);

        let force_vcs_diagnostic = !baselines.is_empty() && metadata.is_retained_vcs_diagnostic();
        let mut authored_files = Vec::new();
        let mut vcs_files = Vec::new();
        let mut effects = BTreeMap::new();
        let mut count_gaps = std::mem::take(&mut self.count_gaps);
        for (abs_path, obs) in baselines {
            if !(self.can_read)(&abs_path)
                || fs::canonicalize(&abs_path)
                    .ok()
                    .is_some_and(|canon| !(self.can_read)(&canon))
            {
                count_gaps.insert(abs_path);
                continue;
            }
            let (after_obs, after_cov) =
                read_bounded_snapshot(&abs_path, !obs.before.is_ignored_file_kind());
            if obs.renamed && matches!(after_obs, ObservedSnapshot::Directory) {
                count_gaps.insert(abs_path.clone());
            }
            let diagnostic =
                force_vcs_diagnostic || obs.provenance == WriteProvenance::VcsDiagnostic;
            let overlap = obs.keys.iter().any(|key| conflicted.contains(key));
            let scope =
                LazyCell::new(|| classify_change_scope(&abs_path, workspace_root, session_tmp));
            if diagnostic || overlap || obs.provenance == WriteProvenance::Mixed {
                count_gaps.insert(abs_path.clone());
            } else if let Some((kind, action)) = endpoint_effect(&obs.before, &after_obs)
                && (kind != PathEffectKind::Directory || obs.directory_entry)
            {
                effects.insert(
                    abs_path.clone(),
                    PathEffect {
                        abs_path: abs_path.clone(),
                        scope: *scope,
                        kind,
                        action,
                        file_count: None,
                    },
                );
            } else if matches!(
                obs.before,
                ObservedSnapshot::Unavailable | ObservedSnapshot::NonRegular
            ) || matches!(
                after_obs,
                ObservedSnapshot::Unavailable | ObservedSnapshot::NonRegular
            ) {
                count_gaps.insert(abs_path.clone());
            }
            if obs.before.is_ignored_file_kind() || after_obs.is_ignored_file_kind() {
                continue;
            }
            let before = obs.before.into_file_snapshot();
            let after = after_obs.into_file_snapshot();
            let mut coverage = obs.coverage.merge(after_cov);
            if overlap {
                coverage = coverage.merge(CoverageStatus::Partial {
                    reason: "concurrent write to same file".to_string(),
                });
            }
            if !partial_reasons.is_empty() {
                coverage = coverage.merge(CoverageStatus::Partial {
                    reason: partial_reasons.join("; "),
                });
            }
            if before == after && coverage == CoverageStatus::Complete {
                continue;
            }
            let rel_path = display_rel_path(workspace_root, &abs_path);
            let scope = *scope;
            let change = PendingFileChange {
                rel_path,
                abs_path,
                moved_from: None,
                before,
                after,
                coverage,
                scope,
            };
            if diagnostic {
                vcs_files.push(change);
            } else {
                authored_files.push(change);
            }
        }

        let mut path_effects =
            settle_directory_counts(effects, count_gaps, partial_reasons.is_empty());
        // Complete text transitions already have a typed file receipt and line counts.
        for file in &authored_files {
            if file.coverage.is_complete() {
                path_effects.remove(&file.abs_path);
            }
        }
        if authored_files.is_empty() && path_effects.is_empty() && vcs_files.is_empty() {
            return Ok(None);
        }

        let store = ChangeHistoryStore::open(store_dir)?;
        let mut vcs_record = None;
        if !vcs_files.is_empty() {
            let mut vcs_meta = metadata.clone();
            vcs_meta.source_kind = ChangeSourceKind::VcsDiagnostic;
            vcs_meta.claim_key = Some(match vcs_meta.claim_key {
                Some(k) => format!("{k}:vcs"),
                None => format!("{}:{}:vcs", vcs_meta.thread_id, vcs_meta.call_id),
            });
            vcs_record = Some(store.record_change(vcs_meta, vcs_files)?);
        }
        if !authored_files.is_empty() || !path_effects.is_empty() {
            let record = store.record_change_with_effects(
                metadata,
                authored_files,
                path_effects.into_values().collect(),
            )?;
            return Ok(Some(record));
        }
        Ok(vcs_record)
    }

    fn should_ignore(&self, path: &Path) -> bool {
        should_ignore_path(
            path,
            &self.ignored_root,
            self.workspace_root.as_deref(),
            &self.ignored_cache_roots,
        )
    }
}

fn endpoint_effect(
    before: &ObservedSnapshot,
    after: &ObservedSnapshot,
) -> Option<(PathEffectKind, PathEffectAction)> {
    let (present, action) = match (before, after) {
        (ObservedSnapshot::Missing, present) => (present, PathEffectAction::Add),
        (present, ObservedSnapshot::Missing) => (present, PathEffectAction::Delete),
        _ => return None,
    };
    let kind = match present {
        ObservedSnapshot::Text(_) | ObservedSnapshot::Binary | ObservedSnapshot::UncapturedFile => {
            PathEffectKind::File
        }
        ObservedSnapshot::Directory => PathEffectKind::Directory,
        _ => return None,
    };
    Some((kind, action))
}

fn settle_directory_counts(
    mut effects: BTreeMap<PathBuf, PathEffect>,
    mut gaps: BTreeSet<PathBuf>,
    complete_window: bool,
) -> BTreeMap<PathBuf, PathEffect> {
    if !complete_window {
        return effects;
    }
    let mut directories = BTreeMap::new();
    for effect in effects
        .values()
        .filter(|e| e.kind == PathEffectKind::Directory)
    {
        directories.insert(effect.abs_path.clone(), (effect.action, Some(0u32)));
        // Hard links and whole renamed subtrees can arrive without a per-file write.
        // Count a new directory only if every immediate child has its own added endpoint.
        if effect.action == PathEffectAction::Add
            && !fs::read_dir(&effect.abs_path).is_ok_and(|mut entries| {
                entries.all(|entry| {
                    entry.is_ok_and(|entry| {
                        effects
                            .get(&entry.path())
                            .is_some_and(|e| e.action == PathEffectAction::Add)
                    })
                })
            })
        {
            gaps.insert(effect.abs_path.clone());
        }
    }
    if directories.is_empty() {
        return effects;
    }
    for effect in effects.values().filter(|e| e.kind == PathEffectKind::File) {
        for parent in effect.abs_path.ancestors().skip(1) {
            if let Some((action, count)) = directories.get_mut(parent)
                && *action == effect.action
            {
                *count = count.and_then(|n| n.checked_add(1));
            }
        }
    }
    for path in gaps {
        for parent in path.ancestors() {
            if let Some((_, count)) = directories.get_mut(parent) {
                *count = None;
            }
        }
    }
    for (path, (_, count)) in directories {
        if let Some(effect) = effects.get_mut(&path) {
            effect.file_count = count;
        }
    }
    effects
}

fn should_ignore_path(
    path: &Path,
    ignored_root: &Path,
    workspace_root: Option<&Path>,
    ignored_cache_roots: &[PathBuf],
) -> bool {
    if is_always_ignored_path(path, ignored_root) {
        return true;
    }
    // Workspace root takes precedence over toolchain cache ignores (for example,
    // if a repository is checked out under an otherwise-ignored cache root).
    if let Some(ws) = workspace_root
        && path.starts_with(ws)
    {
        return false;
    }
    let s = path.to_string_lossy();
    if s.starts_with("/run/user/") {
        return true;
    }
    ignored_cache_roots
        .iter()
        .any(|root| path.starts_with(root))
}

fn is_always_ignored_path(path: &Path, ignored_root: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return true;
    }
    if path.starts_with(ignored_root) {
        return true;
    }
    let s = path.to_string_lossy();
    if s == "/dev/null"
        || s == "/dev/tty"
        || s == "/dev/stdout"
        || s == "/dev/stderr"
        || s.starts_with("/dev/")
        || s.starts_with("/proc/")
        || s.starts_with("/sys/")
    {
        return true;
    }
    is_git_internal_path(path)
}

fn is_git_internal_path(path: &Path) -> bool {
    path.components()
        .any(|comp| matches!(comp, Component::Normal(name) if name == ".git"))
}

fn default_ignored_cache_roots() -> Vec<PathBuf> {
    const HOME_IGNORED_CACHE_PATHS: &[&str] = &[
        ".cache/go-build",
        ".config/go/telemetry",
        "go/pkg/mod/cache",
        ".npm/_cacache",
        ".npm/_logs",
        ".cache/pip",
        ".cache/uv",
        ".cargo/registry",
        ".cargo/git",
    ];
    let non_empty_env_os = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());

    let mut roots = Vec::new();
    if let Some(gocache) = non_empty_env_os("GOCACHE").filter(|v| v != "off") {
        roots.push(PathBuf::from(gocache));
    }
    if let Some(gomodcache) = non_empty_env_os("GOMODCACHE") {
        roots.push(PathBuf::from(gomodcache).join("cache"));
    }
    if let Some(gopath) = non_empty_env_os("GOPATH") {
        roots.extend(
            std::env::split_paths(&gopath)
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join("pkg/mod/cache")),
        );
    }
    if let Some(cargo_home) = non_empty_env_os("CARGO_HOME") {
        let cargo = PathBuf::from(cargo_home);
        roots.push(cargo.join("registry"));
        roots.push(cargo.join("git"));
    }
    if let Some(xdg_runtime) = non_empty_env_os("XDG_RUNTIME_DIR") {
        roots.push(PathBuf::from(xdg_runtime));
    }
    if let Some(home) = non_empty_env_os("HOME") {
        let home = PathBuf::from(home);
        roots.extend(HOME_IGNORED_CACHE_PATHS.iter().map(|rel| home.join(rel)));
    }
    roots
}

pub(crate) fn resolve_canonical_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut tail = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut resolved) = fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return codex_utils_absolute_path::lexically_normalize_path(&resolved);
        }
        if parent == cursor {
            break;
        }
        cursor = parent;
    }
    codex_utils_absolute_path::lexically_normalize_path(path)
}

fn is_non_regular_open_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            err.raw_os_error(),
            Some(libc::ELOOP | libc::ENXIO | libc::EISDIR)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = err;
        false
    }
}

fn read_bounded_snapshot(path: &Path, capture_content: bool) -> (ObservedSnapshot, CoverageStatus) {
    // Check lstat first so symlinks, directories, FIFOs, sockets, and device nodes
    // are classified as non-regular without opening them.
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                return (ObservedSnapshot::Directory, CoverageStatus::Complete);
            }
            if !meta.file_type().is_file() {
                return (ObservedSnapshot::NonRegular, CoverageStatus::Complete);
            }
            if !capture_content {
                return (ObservedSnapshot::UncapturedFile, CoverageStatus::Complete);
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return (ObservedSnapshot::Missing, CoverageStatus::Complete);
        }
        Err(err) => {
            return (
                ObservedSnapshot::Unavailable,
                CoverageStatus::MissingBaseline {
                    reason: err.to_string(),
                },
            );
        }
    }

    let opened = open_observed_file(path).and_then(|file| {
        let metadata = file.metadata()?;
        Ok((file, metadata))
    });
    let (mut file, meta) = match opened {
        Ok(opened) => opened,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return (ObservedSnapshot::Missing, CoverageStatus::Complete);
        }
        Err(err) if is_non_regular_open_error(&err) => {
            return (ObservedSnapshot::NonRegular, CoverageStatus::Complete);
        }
        Err(err) => {
            return (
                ObservedSnapshot::Unavailable,
                CoverageStatus::MissingBaseline {
                    reason: err.to_string(),
                },
            );
        }
    };
    if !meta.file_type().is_file() {
        return (ObservedSnapshot::NonRegular, CoverageStatus::Complete);
    }

    // Sniff the leading bytes BEFORE applying MAX_CAPTURE_FILE_BYTES so large binaries
    // (compiled executables, SQLite databases/WALs, archives, etc.) are ignored rather
    // than reported as partial size-limit captures.
    let mut prefix = Vec::with_capacity((meta.len() as usize).min(FileSnapshot::BINARY_SNIFF_LEN));
    if let Err(err) = (&mut file)
        .take(FileSnapshot::BINARY_SNIFF_LEN as u64)
        .read_to_end(&mut prefix)
    {
        return (
            ObservedSnapshot::Unavailable,
            CoverageStatus::MissingBaseline {
                reason: err.to_string(),
            },
        );
    }
    let prefix_reached_eof = prefix.len() < FileSnapshot::BINARY_SNIFF_LEN;
    if FileSnapshot::is_binary_prefix(&prefix, prefix_reached_eof) {
        return (ObservedSnapshot::Binary, CoverageStatus::Complete);
    }
    if prefix_reached_eof {
        return (
            ObservedSnapshot::Text(Arc::new(FileSnapshot::Present(prefix))),
            CoverageStatus::Complete,
        );
    }

    if meta.len() > MAX_CAPTURE_FILE_BYTES {
        return (
            ObservedSnapshot::UncapturedFile,
            CoverageStatus::Partial {
                reason: format!(
                    "file exceeds {MAX_CAPTURE_FILE_BYTES}-byte capture limit ({} bytes)",
                    meta.len()
                ),
            },
        );
    }
    let remaining_cap = (MAX_CAPTURE_FILE_BYTES as usize - prefix.len()) + 1;
    let mut bytes = prefix;
    match file.take(remaining_cap as u64).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 <= MAX_CAPTURE_FILE_BYTES => {
            if FileSnapshot::is_binary(&bytes) {
                (ObservedSnapshot::Binary, CoverageStatus::Complete)
            } else {
                (
                    ObservedSnapshot::Text(Arc::new(FileSnapshot::Present(bytes))),
                    CoverageStatus::Complete,
                )
            }
        }
        Ok(_) => (
            ObservedSnapshot::UncapturedFile,
            CoverageStatus::Partial {
                reason: format!("file exceeds {MAX_CAPTURE_FILE_BYTES}-byte capture limit"),
            },
        ),
        Err(err) => (
            ObservedSnapshot::Unavailable,
            CoverageStatus::MissingBaseline {
                reason: err.to_string(),
            },
        ),
    }
}

/// Open the canonical observation path without traversing replacement symlinks.
#[cfg(all(unix, not(target_os = "macos")))]
fn open_observed_file(path: &Path) -> io::Result<fs::File> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd as _;
    use std::os::fd::FromRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    #[cfg(target_os = "linux")]
    const OPEN_DIR: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
    #[cfg(not(target_os = "linux"))]
    const OPEN_DIR: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;

    let path = path
        .strip_prefix("/")
        .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "expected an absolute file path"))?;
    let mut components = path.components().peekable();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_DIR)
        .open("/")?;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "non-canonical file path",
            ));
        };
        let name = CString::new(name.as_bytes())?;
        let access = if components.peek().is_some() {
            OPEN_DIR
        } else {
            libc::O_RDONLY | libc::O_NONBLOCK
        };
        // Each call resolves just one name under an already-open directory and creates
        // a new descriptor. The current directory fd remains valid through the call.
        let fd = unsafe {
            libc::openat(
                file.as_raw_fd(),
                name.as_ptr(),
                access | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        file = unsafe { fs::File::from_raw_fd(fd) };
    }
    Ok(file)
}

#[cfg(target_os = "macos")]
fn open_observed_file(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_observed_file(_path: &Path) -> io::Result<fs::File> {
    Err(io::Error::from(ErrorKind::Unsupported))
}

fn display_rel_path(workspace_root: &Path, abs: &Path) -> String {
    let rel = abs.strip_prefix(workspace_root).unwrap_or_else(|_| {
        if let Ok(canonical_root) = fs::canonicalize(workspace_root) {
            abs.strip_prefix(&canonical_root).unwrap_or(abs)
        } else {
            abs
        }
    });
    rel.to_string_lossy().replace('\\', "/")
}
