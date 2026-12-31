use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use lru::LruCache;

use super::CompositionMode;
use super::WorkspaceLineTotals;
use super::count_lines;
use super::file_endpoints;
use super::fold_transitions;
use super::normalize_review_moves;
use super::snapshot_text_diff;
use crate::ChangeHistoryError;
use crate::ChangeHistoryStore;
use crate::ChangeId;
use crate::ChangeRecord;
use crate::ChangeScope;
use crate::FileState;
use crate::store::is_valid_sha256_hex;

#[derive(Hash, PartialEq, Eq)]
enum Endpoint {
    Missing,
    Blob {
        hash: String,
        fingerprint: BlobFingerprint,
    },
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct BlobFingerprint {
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

#[derive(Clone, Copy)]
struct BlobObservation {
    byte_len: u64,
    fingerprint: BlobFingerprint,
}

impl BlobObservation {
    fn read(store: &ChangeHistoryStore, hash: &str) -> Option<Self> {
        if !is_valid_sha256_hex(hash) {
            return None;
        }
        let metadata = std::fs::metadata(store.blob_path(hash)).ok()?;
        Some(Self {
            byte_len: metadata.len(),
            fingerprint: BlobFingerprint {
                modified: metadata.modified().ok()?,
                #[cfg(unix)]
                identity: {
                    use std::os::unix::fs::MetadataExt;
                    (
                        metadata.dev(),
                        metadata.ino(),
                        metadata.ctime(),
                        metadata.ctime_nsec(),
                    )
                },
            },
        })
    }
}

type Pair = (PathBuf, Endpoint, Endpoint);
#[derive(Clone, Copy)]
enum PairStats {
    Binary,
    Text,
    Counted { added: usize, removed: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspect {
    TextOnly,
    CountLines,
}

/// Bounded, process-local memo of verified before/after line counts. Retains
/// neither file contents nor attribution; each query folds its own records.
pub struct LineCountCache(Mutex<LruCache<Pair, PairStats>>);

const LINE_COUNT_CACHE_CAPACITY: NonZeroUsize = match NonZeroUsize::new(65536) {
    Some(capacity) => capacity,
    None => unreachable!(),
};

impl Default for LineCountCache {
    fn default() -> Self {
        Self(Mutex::new(LruCache::new(LINE_COUNT_CACHE_CAPACITY)))
    }
}

impl LineCountCache {
    pub fn query<'a>(&'a self, store: &'a ChangeHistoryStore) -> LineCountQuery<'a> {
        LineCountQuery {
            cache: self,
            store,
            blobs: HashMap::new(),
        }
    }
}

/// Line counts for one store in one request. Sharing this query between totals
/// projections reuses filesystem observations without carrying them into later
/// requests, where a blob may have disappeared or changed.
pub struct LineCountQuery<'a> {
    cache: &'a LineCountCache,
    store: &'a ChangeHistoryStore,
    blobs: HashMap<String, Option<BlobObservation>>,
}

impl LineCountQuery<'_> {
    fn endpoint(&mut self, state: &FileState) -> Option<Endpoint> {
        let Some((blob_hash, byte_len, _)) = state.blob() else {
            return matches!(state, FileState::Missing).then_some(Endpoint::Missing);
        };
        let observation = match self.blobs.get(blob_hash) {
            Some(observation) => *observation,
            None => {
                let observation = BlobObservation::read(self.store, blob_hash);
                self.blobs.insert(blob_hash.to_string(), observation);
                observation
            }
        }?;
        // Every record must agree with the observed size, even for a shared hash.
        (observation.byte_len == byte_len).then(|| Endpoint::Blob {
            hash: blob_hash.to_owned(),
            fingerprint: observation.fingerprint,
        })
    }

    fn inspect(
        &mut self,
        first_id: &ChangeId,
        before: &FileState,
        last_id: &ChangeId,
        after: &FileState,
        purpose: Inspect,
    ) -> Result<PairStats, ChangeHistoryError> {
        // Typed binary, unknown and mode-only transitions have no text hunks.
        // These metadata queries do not need to open or hash multi-GiB blobs.
        if before.is_binary()
            || after.is_binary()
            || matches!(before, FileState::Unknown)
            || matches!(after, FileState::Unknown)
            || before.content_hash() == after.content_hash()
        {
            return Ok(PairStats::Counted {
                added: 0,
                removed: 0,
            });
        }
        // A deleted or replaced blob must still go through the store's normal
        // missing/corrupt evidence checks even if its counts were cached.
        let key = self
            .endpoint(before)
            .zip(self.endpoint(after))
            .map(|(a, b)| (self.store.root().to_owned(), a, b));
        if let Some(key) = &key
            && let Some(stats) = self
                .cache
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(key)
                .copied()
            && (purpose == Inspect::TextOnly || !matches!(stats, PairStats::Text))
        {
            return Ok(stats);
        }
        let before = self.store.read_file_state(first_id, before)?;
        let after = self.store.read_file_state(last_id, after)?;
        let stats = match purpose {
            Inspect::TextOnly if !before.is_binary_snapshot() && !after.is_binary_snapshot() => {
                PairStats::Text
            }
            Inspect::TextOnly => PairStats::Binary,
            Inspect::CountLines => match snapshot_text_diff(&before, &after) {
                Some(diff) => {
                    let (added, removed) = count_lines(&diff);
                    PairStats::Counted { added, removed }
                }
                None => PairStats::Binary,
            },
        };
        if let Some(key) = key {
            let mut cache = self
                .cache
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // A concurrent classification must not evict computed counts.
            if !matches!(stats, PairStats::Text) || !cache.contains(&key) {
                cache.put(key, stats);
            }
        }
        Ok(stats)
    }

    pub fn workspace_totals(
        &mut self,
        records: &[ChangeRecord],
    ) -> Result<WorkspaceLineTotals, ChangeHistoryError> {
        let normalized: Vec<_> = records
            .iter()
            .map(|record| {
                if record.files.iter().any(|file| file.moved_from.is_some()) {
                    let mut logical = record.clone();
                    normalize_review_moves(&mut logical);
                    std::borrow::Cow::Owned(logical)
                } else {
                    std::borrow::Cow::Borrowed(record)
                }
            })
            .collect();
        let files = file_endpoints(
            normalized.iter().map(std::convert::AsRef::as_ref),
            Some(ChangeScope::Workspace),
        );
        let mut totals = WorkspaceLineTotals {
            files: files.iter().filter(|group| group.has_change()).count(),
            incomplete: records.iter().any(|record| record.incomplete.is_some())
                || files.iter().any(|group| !group.coverage_notes.is_empty()),
            ..Default::default()
        };
        if !totals.incomplete {
            for file in files {
                if file.first.before == file.last.after {
                    continue;
                }
                let PairStats::Counted { added, removed } = self.inspect(
                    file.first_id,
                    &file.first.before,
                    file.last_id,
                    &file.last.after,
                    Inspect::CountLines,
                )?
                else {
                    totals.incomplete = true;
                    break;
                };
                totals.additions += added;
                totals.deletions += removed;
            }
        }
        Ok(totals)
    }

    /// Net counts for one author's captures, grouped by absolute path just
    /// like per-author file statistics. Gaps count as files, not known lines.
    pub fn caller_totals<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ChangeRecord>,
    ) -> Result<(usize, usize, usize), ChangeHistoryError> {
        let files = fold_transitions(
            records,
            &[],
            &mut CompositionMode::StrictRead,
            |record, file| {
                let stats = self.inspect(
                    &record.id,
                    &file.before,
                    &record.id,
                    &file.after,
                    Inspect::TextOnly,
                )?;
                Ok((!matches!(stats, PairStats::Binary)).then_some((&file.before, &file.after)))
            },
        )?;
        let (mut files_changed, mut added, mut removed) = (0, 0, 0);
        for file in files {
            if !file.has_change() {
                continue;
            }
            files_changed += 1;
            if file.coverage_notes.is_empty()
                && let Some(first) = file.change_ids.first()
                && let Some(last) = file.change_ids.last()
                && let PairStats::Counted {
                    added: a,
                    removed: d,
                } = self.inspect(first, file.before, last, file.after, Inspect::CountLines)?
            {
                added += a;
                removed += d;
            }
        }
        Ok((files_changed, added, removed))
    }
}
