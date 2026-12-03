use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use lru::LruCache;

use super::CompositionMode;
use super::count_lines;
use super::fold_transitions;
use super::snapshot_text_diff;
use crate::ChangeHistoryError;
use crate::ChangeHistoryStore;
use crate::ChangeId;
use crate::ChangeRecord;
use crate::FileState;
use crate::store::is_valid_sha256_hex;

#[derive(Hash, PartialEq, Eq)]
enum Endpoint {
    Missing,
    Blob {
        hash: String,
        modified: SystemTime,
        #[cfg(unix)]
        identity: (u64, u64, i64, i64),
    },
}

impl Endpoint {
    fn verified_key(store: &ChangeHistoryStore, state: &FileState) -> Option<Self> {
        let FileState::Present {
            blob_hash,
            byte_len,
            ..
        } = state
        else {
            return Some(Self::Missing);
        };
        if !is_valid_sha256_hex(blob_hash) {
            return None;
        }
        let metadata = std::fs::metadata(store.blob_path(blob_hash)).ok()?;
        if metadata.len() != *byte_len {
            return None;
        }
        Some(Self::Blob {
            hash: blob_hash.clone(),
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
        })
    }
}

type Pair = (PathBuf, Endpoint, Endpoint);
#[derive(Clone, Copy)]
pub(super) enum PairStats {
    Binary,
    Text,
    Counted { added: usize, removed: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Inspect {
    TextOnly,
    CountLines,
}

/// Bounded, process-local memo of verified before/after line counts. Retains
/// neither file contents nor attribution; each query folds its own records.
pub struct LineCountCache(Mutex<LruCache<Pair, PairStats>>);

impl Default for LineCountCache {
    fn default() -> Self {
        Self(Mutex::new(LruCache::new(NonZeroUsize::new(65536).unwrap())))
    }
}

impl LineCountCache {
    pub(super) fn inspect(
        &self,
        store: &ChangeHistoryStore,
        first_id: &ChangeId,
        before: &FileState,
        last_id: &ChangeId,
        after: &FileState,
        purpose: Inspect,
    ) -> Result<PairStats, ChangeHistoryError> {
        // A deleted or replaced blob must still go through the store's normal
        // missing/corrupt evidence checks even if its counts were cached.
        let key = Endpoint::verified_key(store, before)
            .zip(Endpoint::verified_key(store, after))
            .map(|(a, b)| (store.root().to_owned(), a, b));
        if let Some(key) = &key
            && let Some(stats) = self.0.lock().unwrap().get(key).copied()
            && (purpose == Inspect::TextOnly || !matches!(stats, PairStats::Text))
        {
            return Ok(stats);
        }
        let before = store.read_file_state(first_id, before)?;
        let after = store.read_file_state(last_id, after)?;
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
            let mut cache = self.0.lock().unwrap();
            // A concurrent classification must not evict computed counts.
            if !matches!(stats, PairStats::Text) || !cache.contains(&key) {
                cache.put(key, stats);
            }
        }
        Ok(stats)
    }

    /// Net counts for one author's captures, grouped by absolute path just
    /// like per-author file statistics. Gaps count as files, not known lines.
    pub fn caller_totals(
        &self,
        store: &ChangeHistoryStore,
        records: &[ChangeRecord],
    ) -> Result<(usize, usize, usize), ChangeHistoryError> {
        let workspaces: BTreeMap<_, _> = records
            .iter()
            .map(|r| (&r.id, &r.metadata.workspace_root))
            .collect();
        let files = fold_transitions(records, &[], CompositionMode::StrictRead, |record, file| {
            let stats = self.inspect(
                store,
                &record.id,
                &file.before,
                &record.id,
                &file.after,
                Inspect::TextOnly,
            )?;
            Ok((!matches!(stats, PairStats::Binary)).then_some((&file.before, &file.after)))
        })?;
        let (mut files_changed, mut added, mut removed) = (0, 0, 0);
        for file in files {
            if !file.has_change() {
                continue;
            }
            files_changed += 1;
            let first = &file.change_ids[0];
            let last = file.change_ids.last().expect("transition has an origin");
            if file.coverage_notes.is_empty()
                && file.abs_path.starts_with(workspaces[last])
                && let PairStats::Counted {
                    added: a,
                    removed: d,
                } = self.inspect(
                    store,
                    first,
                    file.before,
                    last,
                    file.after,
                    Inspect::CountLines,
                )?
            {
                added += a;
                removed += d;
            }
        }
        Ok((files_changed, added, removed))
    }
}
