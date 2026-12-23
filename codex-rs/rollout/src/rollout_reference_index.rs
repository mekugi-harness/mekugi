//! Indexes direct fork references and attached children found in local rollout files.

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use codex_protocol::RolloutId;
use codex_protocol::ThreadId;
use codex_protocol::protocol::HistoryPosition;
use codex_protocol::protocol::ThreadHistoryMode;
use serde::Deserialize;

use crate::ARCHIVED_SESSIONS_SUBDIR;
use crate::SESSIONS_SUBDIR;
use crate::compression::RolloutFile;
use crate::rollout_file_name::RolloutFileName;

const MAX_SCAN_WORKERS: usize = 16;

/// Fork relationships discovered from local rollout metadata.
///
/// Rollouts are indexed by immutable rollout IDs, not a thread's selected lineage. Attached
/// children refer to their parent's stable thread ID.
#[derive(Debug, Default)]
pub struct RolloutReferenceIndex {
    rollouts_by_id: HashMap<RolloutId, IndexedRollout>,
    reference_counts_by_rollout: HashMap<RolloutId, usize>,
}

/// Process-local cache of rollout reference metadata keyed by path and file metadata fingerprint.
///
/// Reuses unchanged rollout headers across repeated scans (such as `thread/delete` pre-validation
/// followed by locked deletion) while re-reading modified or newly discovered files.
#[derive(Debug, Default)]
pub struct RolloutReferenceIndexCache {
    entries: Mutex<HashMap<PathBuf, CachedRolloutMeta>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileFingerprint {
    fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RolloutReferenceMeta {
    thread_id: ThreadId,
    history_base: Option<HistoryPosition>,
    attached_to_thread_id: Option<ThreadId>,
}

#[derive(Clone, Copy, Debug)]
struct CachedRolloutMeta {
    fingerprint: FileFingerprint,
    meta: Option<RolloutReferenceMeta>,
}

struct ScanCandidate {
    rollout_id: RolloutId,
    path: PathBuf,
    fingerprint: Option<FileFingerprint>,
}

#[derive(Debug)]
struct IndexedRollout {
    thread_id: ThreadId,
    path: PathBuf,
    history_base: Option<HistoryPosition>,
    attached_to_thread_id: Option<ThreadId>,
}

#[derive(Deserialize)]
struct ReferenceSessionMetaLine<'a> {
    #[serde(rename = "type")]
    record_type: &'a str,
    payload: ReferenceSessionMeta,
}

#[derive(Deserialize)]
struct ReferenceRecordType<'a> {
    #[serde(rename = "type")]
    record_type: &'a str,
}

#[derive(Deserialize)]
struct ReferenceSessionMeta {
    id: ThreadId,
    #[serde(default)]
    forked_from_id: Option<ThreadId>,
    #[serde(default)]
    attached_thread: bool,
    #[serde(default)]
    history_mode: ThreadHistoryMode,
    #[serde(default)]
    history_base: Option<HistoryPosition>,
}

impl RolloutReferenceIndexCache {
    /// Scans active and archived local rollout metadata, reusing cached headers for unchanged files.
    pub async fn scan(&self, codex_home: &Path) -> io::Result<RolloutReferenceIndex> {
        let roots = vec![
            codex_home.join(ARCHIVED_SESSIONS_SUBDIR),
            codex_home.join(SESSIONS_SUBDIR),
        ];
        let candidates = tokio::task::spawn_blocking(move || {
            collect_candidates(roots, /*thread_ids*/ None, /*with_fp*/ true)
        })
        .await
        .map_err(io::Error::other)??;

        let mut resolved: Vec<Option<RolloutReferenceMeta>> = vec![None; candidates.len()];
        let mut misses: Vec<(usize, PathBuf)> = Vec::new();
        {
            let cache = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (idx, candidate) in candidates.iter().enumerate() {
                if let Some(fp) = candidate.fingerprint
                    && let Some(cached) = cache.get(&candidate.path)
                    && cached.fingerprint == fp
                {
                    resolved[idx] = cached.meta;
                } else {
                    misses.push((idx, candidate.path.clone()));
                }
            }
        }

        if !misses.is_empty() {
            let read_results = tokio::task::spawn_blocking(move || read_metas_parallel(&misses))
                .await
                .map_err(io::Error::other)?;
            for (idx, meta) in read_results {
                resolved[idx] = meta;
            }
        }

        {
            let mut cache = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut next_cache = HashMap::with_capacity(candidates.len());
            for (candidate, meta) in candidates.iter().zip(resolved.iter().copied()) {
                if let Some(fingerprint) = candidate.fingerprint {
                    next_cache.insert(
                        candidate.path.clone(),
                        CachedRolloutMeta { fingerprint, meta },
                    );
                }
            }
            *cache = next_cache;
        }

        Ok(build_index(candidates, resolved))
    }
}

impl RolloutReferenceIndex {
    /// Scans active and archived local rollout metadata.
    pub async fn scan(codex_home: &Path) -> io::Result<Self> {
        Self::scan_paths(
            vec![
                codex_home.join(ARCHIVED_SESSIONS_SUBDIR),
                codex_home.join(SESSIONS_SUBDIR),
            ],
            /*thread_ids*/ None,
        )
        .await
    }

    /// Scans only unarchived rollouts to locate files that still need to be archived.
    ///
    /// Reference counts exclude archived history and must not be used to decide whether a
    /// rollout can be deleted or compressed.
    pub async fn scan_unarchived(codex_home: &Path) -> io::Result<Self> {
        Self::scan_paths(
            vec![codex_home.join(SESSIONS_SUBDIR)],
            /*thread_ids*/ None,
        )
        .await
    }

    /// Scans unarchived files whose canonical filenames belong to the requested threads.
    ///
    /// Skips unrelated rollout contents, including compressed files. Metadata still determines
    /// ownership among the candidates. Reference counts are partial and must not be used to
    /// decide whether a rollout can be deleted or compressed.
    pub async fn scan_unarchived_threads(
        codex_home: &Path,
        thread_ids: &[ThreadId],
    ) -> io::Result<Self> {
        let thread_ids = thread_ids.iter().copied().collect();
        Self::scan_paths(vec![codex_home.join(SESSIONS_SUBDIR)], Some(thread_ids)).await
    }

    /// Scans archived files whose canonical filenames belong to the requested threads.
    ///
    /// Metadata still determines ownership among the candidates. Reference counts are partial
    /// and must not be used to decide whether a rollout can be deleted or compressed.
    pub async fn scan_archived_threads(
        codex_home: &Path,
        thread_ids: &[ThreadId],
    ) -> io::Result<Self> {
        let thread_ids = thread_ids.iter().copied().collect();
        Self::scan_paths(
            vec![codex_home.join(ARCHIVED_SESSIONS_SUBDIR)],
            Some(thread_ids),
        )
        .await
    }

    async fn scan_paths(
        stack: Vec<PathBuf>,
        thread_ids: Option<HashSet<ThreadId>>,
    ) -> io::Result<Self> {
        tokio::task::spawn_blocking(move || {
            let candidates =
                collect_candidates(stack, thread_ids.as_ref(), /*with_fp*/ false)?;
            let jobs: Vec<(usize, PathBuf)> = candidates
                .iter()
                .enumerate()
                .map(|(idx, candidate)| (idx, candidate.path.clone()))
                .collect();
            let mut resolved = vec![None; candidates.len()];
            for (idx, meta) in read_metas_parallel(&jobs) {
                resolved[idx] = meta;
            }
            Ok(build_index(candidates, resolved))
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Returns how many other discovered rollouts directly reference `rollout_id`.
    pub fn reference_count(&self, rollout_id: RolloutId) -> usize {
        self.reference_counts_by_rollout
            .get(&rollout_id)
            .copied()
            .unwrap_or_default()
    }

    /// Returns the direct history-base edge for `rollout_id`, if one was discovered.
    pub fn history_base(&self, rollout_id: RolloutId) -> Option<&HistoryPosition> {
        self.rollouts_by_id
            .get(&rollout_id)
            .and_then(|rollout| rollout.history_base.as_ref())
    }

    /// Find an indexed attached child of any candidate parent.
    pub fn attached_child(&self, parent_thread_ids: &[ThreadId]) -> Option<ThreadId> {
        let parents: HashSet<_> = parent_thread_ids.iter().copied().collect();
        self.rollouts_by_id.values().find_map(|rollout| {
            rollout
                .attached_to_thread_id
                .filter(|parent| parents.contains(parent))
                .map(|_| rollout.thread_id)
        })
    }

    /// Returns rollout IDs and paths whose session metadata belongs to `thread_id`.
    pub fn rollouts_for_thread(
        &self,
        thread_id: ThreadId,
    ) -> impl Iterator<Item = (RolloutId, &Path)> {
        self.rollouts_by_id
            .iter()
            .filter(move |(_, rollout)| rollout.thread_id == thread_id)
            .map(|(rollout_id, rollout)| (*rollout_id, rollout.path.as_path()))
    }
}

fn collect_candidates(
    mut stack: Vec<PathBuf>,
    thread_ids: Option<&HashSet<ThreadId>>,
    with_fp: bool,
) -> io::Result<Vec<ScanCandidate>> {
    let mut candidates = Vec::new();
    while let Some(directory) = stack.pop() {
        let entries = match std::fs::read_dir(directory.as_path()) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let Some(rollout_file) = RolloutFile::from_path(path) else {
                continue;
            };
            let Some(file_name) = RolloutFileName::parse(rollout_file.plain_file_name()) else {
                continue;
            };
            if thread_ids.is_some_and(|ids| !ids.contains(&file_name.thread_id())) {
                continue;
            }
            let fingerprint = if with_fp {
                entry
                    .metadata()
                    .ok()
                    .map(|meta| FileFingerprint::from_metadata(&meta))
            } else {
                None
            };
            candidates.push(ScanCandidate {
                rollout_id: file_name.rollout_id(),
                path: rollout_file.into_path(),
                fingerprint,
            });
        }
    }
    Ok(candidates)
}

fn read_metas_parallel(jobs: &[(usize, PathBuf)]) -> Vec<(usize, Option<RolloutReferenceMeta>)> {
    if jobs.is_empty() {
        return Vec::new();
    }
    let worker_count = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .min(MAX_SCAN_WORKERS)
        .min(jobs.len());
    if worker_count <= 1 || jobs.len() <= 4 {
        return jobs
            .iter()
            .map(|(idx, path)| (*idx, read_rollout_reference_meta(path.as_path())))
            .collect();
    }

    let next_index = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next_index = &next_index;
            handles.push(scope.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some((idx, path)) = jobs.get(i) else {
                        break;
                    };
                    local.push((*idx, read_rollout_reference_meta(path.as_path())));
                }
                local
            }));
        }
        let mut out = Vec::with_capacity(jobs.len());
        for handle in handles {
            if let Ok(local) = handle.join() {
                out.extend(local);
            }
        }
        out
    })
}

fn open_sync_rollout_reader(path: &Path) -> io::Result<BufReader<Box<dyn Read>>> {
    let file = File::open(path)?;
    let reader: Box<dyn Read> = if path.extension() == Some(OsStr::new("zst")) {
        Box::new(zstd::Decoder::new(file)?)
    } else {
        Box::new(file)
    };
    Ok(BufReader::new(reader))
}

fn read_rollout_reference_meta(path: &Path) -> Option<RolloutReferenceMeta> {
    let mut reader = open_sync_rollout_reader(path).ok()?;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).ok()?;
        if bytes_read == 0 {
            return None;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<ReferenceSessionMetaLine<'_>>(trimmed)
            && parsed.record_type == "session_meta"
        {
            let ReferenceSessionMeta {
                id,
                forked_from_id,
                attached_thread,
                history_mode,
                history_base,
            } = parsed.payload;
            match history_mode {
                ThreadHistoryMode::Legacy | ThreadHistoryMode::Paginated => {}
            }
            return Some(RolloutReferenceMeta {
                thread_id: id,
                history_base,
                attached_to_thread_id: forked_from_id.filter(|_| attached_thread),
            });
        }
        if let Ok(record) = serde_json::from_str::<ReferenceRecordType<'_>>(trimmed) {
            match record.record_type {
                "response_item" | "inter_agent_communication" => return None,
                "session_meta" => {
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
                        && crate::recorder::reject_unknown_thread_history_mode(&value).is_err()
                    {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
}

fn build_index(
    candidates: Vec<ScanCandidate>,
    resolved: Vec<Option<RolloutReferenceMeta>>,
) -> RolloutReferenceIndex {
    let mut rollouts_by_id = HashMap::new();
    for (candidate, meta) in candidates.into_iter().zip(resolved) {
        let Some(meta) = meta else {
            continue;
        };
        if let Entry::Vacant(entry) = rollouts_by_id.entry(candidate.rollout_id) {
            entry.insert(IndexedRollout {
                thread_id: meta.thread_id,
                path: candidate.path,
                history_base: meta.history_base,
                attached_to_thread_id: meta.attached_to_thread_id,
            });
        }
    }

    let mut reference_counts_by_rollout = HashMap::new();
    for (rollout_id, rollout) in &rollouts_by_id {
        let Some(history_base) = rollout.history_base else {
            continue;
        };
        if history_base.thread_id == *rollout_id {
            continue;
        }
        *reference_counts_by_rollout
            .entry(history_base.thread_id)
            .or_default() += 1;
    }
    RolloutReferenceIndex {
        rollouts_by_id,
        reference_counts_by_rollout,
    }
}

#[cfg(test)]
#[path = "rollout_reference_index_tests.rs"]
mod tests;
