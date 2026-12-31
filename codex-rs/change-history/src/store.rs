use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use crate::CapturedEvidence;
use crate::error::ChangeHistoryError;
use crate::identity::ChangeId;
use crate::identity::UNATTRIBUTED_STREAM;
use crate::identity::stream_name_from_index;
use crate::model::CURRENT_SCHEMA_VERSION;
use crate::model::ChangeAuthor;
use crate::model::ChangeIndexEntry;
use crate::model::ChangeMetadata;
use crate::model::ChangeRecord;
use crate::model::ChangeScope;
use crate::model::EntryKind;
use crate::model::FileChangeKind;
use crate::model::FileEvidence;
use crate::model::FileSnapshot;
use crate::model::FileState;
use crate::model::PendingFileChange;

const BLOBS_DIR: &str = "blobs";
const RECORDS_DIR: &str = "records";
const INDEX_FILE: &str = "index.json";
const LOCK_FILE: &str = "store.lock";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoreIndex {
    schema_version: u32,
    next_sequence: u64,
    /// Maps `thread_id -> stream_name` (e.g. `"a"`, `"b"`).
    thread_streams: BTreeMap<String, String>,
    /// Maps `stream_name -> next_number` (1-based).
    stream_next: BTreeMap<String, u64>,
    /// Ordered list of published change entries.
    #[serde(deserialize_with = "read_entries")]
    entries: Vec<ChangeIndexEntry>,
}

// Read mixed indexes without reusing retired IDs or accepting malformed current entries.
fn read_entries<'de, D>(deserializer: D) -> Result<Vec<ChangeIndexEntry>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    enum RetiredSource {
        #[serde(
            rename = "apply_patch",
            alias = "shell_write",
            alias = "user_shell",
            alias = "vcs_diagnostic"
        )]
        Capture,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StoredEntry {
        Current(ChangeIndexEntry),
        Retired {
            #[serde(rename = "source_kind")]
            _source: RetiredSource,
        },
    }

    Ok(Vec::<StoredEntry>::deserialize(deserializer)?
        .into_iter()
        .filter_map(|entry| match entry {
            StoredEntry::Current(entry) => Some(entry),
            StoredEntry::Retired { .. } => None,
        })
        .collect())
}

impl StoreIndex {
    fn new() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            next_sequence: 1,
            thread_streams: BTreeMap::new(),
            stream_next: BTreeMap::new(),
            entries: Vec::new(),
        }
    }
}

/// One operation awaiting ordered publication from an executor journal.
pub struct PendingCapture {
    pub metadata: ChangeMetadata,
    pub evidence: CapturedEvidence,
    pub started_at_ms: Option<i64>,
}

/// Shared durable per-session change-history store.
///
/// Uses cross-process file locking (`store.lock`) and atomic temp-file renames
/// to enforce persist-before-publish semantics: all content-addressed blobs and
/// the immutable change record are written and synced before `index.json`
/// publishes the change ID.
#[derive(Clone, Debug)]
pub struct ChangeHistoryStore {
    root: PathBuf,
}

impl ChangeHistoryStore {
    /// Open or initialize a change-history store at `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, ChangeHistoryError> {
        let root = root.into();
        fs::create_dir_all(root.join(BLOBS_DIR)).map_err(|err| {
            ChangeHistoryError::Storage(format!(
                "create blobs dir {}: {err}",
                root.join(BLOBS_DIR).display()
            ))
        })?;
        fs::create_dir_all(root.join(RECORDS_DIR)).map_err(|err| {
            ChangeHistoryError::Storage(format!(
                "create records dir {}: {err}",
                root.join(RECORDS_DIR).display()
            ))
        })?;
        Ok(Self { root })
    }

    /// Open an existing store without creating missing directories.
    pub fn open_existing(root: impl Into<PathBuf>) -> Result<Self, ChangeHistoryError> {
        let root = root.into();
        match fs::metadata(&root) {
            Ok(meta) if meta.is_dir() => {}
            Err(err) if missing_entry(&root, &err) => {
                return Err(ChangeHistoryError::MissingStore(root));
            }
            Ok(_) => {
                return Err(ChangeHistoryError::Storage(format!(
                    "not a directory: {}",
                    root.display()
                )));
            }
            Err(err) => {
                return Err(ChangeHistoryError::Storage(format!(
                    "inspect store {}: {err}",
                    root.display()
                )));
            }
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Persist all file baselines/snapshots and publish a new [`ChangeRecord`].
    ///
    /// Persist-before-publish: if any blob or record write fails, `index.json`
    /// is untouched and the error is returned explicitly.
    pub fn record_change(
        &self,
        metadata: ChangeMetadata,
        pending_files: Vec<PendingFileChange>,
    ) -> Result<ChangeRecord, ChangeHistoryError> {
        let _lock = self.acquire_exclusive_lock()?;
        let mut index = self.read_index_locked()?;
        let evidence = {
            let mut files = Vec::with_capacity(pending_files.len());
            for pending in pending_files {
                let before = self.persist_snapshot(&pending.before)?;
                let after = self.persist_snapshot(&pending.after)?;
                let kind = match &pending.moved_from {
                    Some(from) => FileChangeKind::Move { from: from.clone() },
                    None => FileChangeKind::from_endpoints(&before, &after),
                };
                files.push(FileEvidence {
                    rel_path: pending.rel_path,
                    abs_path: pending.abs_path,
                    moved_from: pending.moved_from,
                    kind,
                    before,
                    after,
                    coverage: pending.coverage,
                    scope: pending.scope,
                });
            }
            CapturedEvidence::new(files, None, Vec::new())
        };
        let record = self.append(&mut index, metadata, None, evidence)?;
        self.write_index_locked(&index)?;
        Ok(record)
    }

    /// Stage the raw bytes of one endpoint without retaining them in memory.
    /// Symlinks carry their target bytes, directories carry an empty stream.
    /// Staging alone does not allocate or publish a change ID.
    pub fn stage_blob(
        &self,
        mut reader: impl Read,
        entry: EntryKind,
    ) -> Result<FileState, ChangeHistoryError> {
        let mut writer = self.blob_writer(entry)?;
        io::copy(&mut reader, &mut writer)
            .map_err(|err| ChangeHistoryError::Storage(format!("stage blob: {err}")))?;
        writer.finish()
    }

    /// Begin a staged endpoint from a producer that delivers chunks by writing.
    pub fn blob_writer(&self, entry: EntryKind) -> Result<StagedBlobWriter, ChangeHistoryError> {
        let blobs = self.root.join(BLOBS_DIR);
        let tmp = tempfile::NamedTempFile::new_in(&blobs).map_err(|err| {
            ChangeHistoryError::Storage(format!("stage blob in {}: {err}", blobs.display()))
        })?;
        Ok(StagedBlobWriter {
            entry,
            writer: BlobWriter::new(tmp),
        })
    }

    /// Verify staged endpoints in this store before publishing their operation.
    /// Staging and verification do not hold the index lock or block another reader.
    pub fn record_evidence(
        &self,
        metadata: ChangeMetadata,
        files: Vec<FileEvidence>,
        started_at_ms: Option<i64>,
        incomplete: Option<String>,
    ) -> Result<ChangeRecord, ChangeHistoryError> {
        self.record_captured(
            metadata,
            CapturedEvidence::new(files, incomplete, Vec::new()),
            started_at_ms,
        )
    }

    pub fn record_captured(
        &self,
        metadata: ChangeMetadata,
        evidence: CapturedEvidence,
        started_at_ms: Option<i64>,
    ) -> Result<ChangeRecord, ChangeHistoryError> {
        self.verify(&metadata, &evidence, &mut HashSet::new())?;
        let _lock = self.acquire_exclusive_lock()?;
        let mut index = self.read_index_locked()?;
        let record = self.append(&mut index, metadata, started_at_ms, evidence)?;
        self.write_index_locked(&index)?;
        Ok(record)
    }

    /// Publish independent operations in order with one index replacement.
    /// Per-operation failures do not discard adjacent edits. A lock or index
    /// failure instead fails the entire publication, with no IDs announced.
    pub fn record_captured_batch(
        &self,
        captures: Vec<PendingCapture>,
    ) -> Result<Vec<Result<ChangeRecord, ChangeHistoryError>>, ChangeHistoryError> {
        let mut verified = HashSet::new();
        let checks: Vec<_> = captures
            .iter()
            .map(|capture| self.verify(&capture.metadata, &capture.evidence, &mut verified))
            .collect();
        let _lock = self.acquire_exclusive_lock()?;
        let mut index = self.read_index_locked()?;
        let mut results = Vec::with_capacity(captures.len());
        for (capture, check) in captures.into_iter().zip(checks) {
            results.push(check.and_then(|()| {
                self.append(
                    &mut index,
                    capture.metadata,
                    capture.started_at_ms,
                    capture.evidence,
                )
            }));
        }
        if results.iter().any(Result::is_ok) {
            self.write_index_locked(&index)?;
        }
        Ok(results)
    }

    fn verify<'a>(
        &self,
        metadata: &ChangeMetadata,
        evidence: &'a CapturedEvidence,
        verified: &mut HashSet<(&'a str, u64, bool)>,
    ) -> Result<(), ChangeHistoryError> {
        for file in &evidence.files {
            for state in [&file.before, &file.after] {
                if let Some(blob) = state.blob() {
                    validate_entry_length(state.entry_kind(), blob.1)?;
                    if !verified.contains(&blob) {
                        self.copy_verified_blob(&metadata.call_id, blob, io::sink())?;
                        verified.insert(blob);
                    }
                } else if matches!(state, FileState::Unknown)
                    && file.coverage.is_complete()
                    && evidence.incomplete.is_none()
                {
                    return Err(ChangeHistoryError::Storage(format!(
                        "unknown endpoint with complete coverage: {}",
                        file.abs_path.display()
                    )));
                }
            }
        }
        Ok(())
    }

    fn append(
        &self,
        index: &mut StoreIndex,
        mut metadata: ChangeMetadata,
        started_at_ms: Option<i64>,
        evidence: CapturedEvidence,
    ) -> Result<ChangeRecord, ChangeHistoryError> {
        let CapturedEvidence {
            shell_roots,
            checkouts,
            files,
            incomplete,
            ..
        } = evidence;

        // Allocate stream and monotonic ChangeId in memory.
        let author = metadata.effective_author();
        let (stream, next_num, id) = if author.is_unattributed() {
            metadata.author = Some(ChangeAuthor::Unattributed);
            let next_num = *index.stream_next.get(UNATTRIBUTED_STREAM).unwrap_or(&1);
            let id = ChangeId::new_unattributed(next_num)?;
            (UNATTRIBUTED_STREAM.to_string(), next_num, id)
        } else {
            metadata.author = Some(author);
            let stream = index
                .thread_streams
                .get(&metadata.thread_id)
                .cloned()
                .unwrap_or_else(|| stream_name_from_index(index.thread_streams.len()));
            let next_num = *index.stream_next.get(&stream).unwrap_or(&1);
            let id = ChangeId::new(&stream, next_num)?;
            (stream, next_num, id)
        };
        let sequence = index.next_sequence;

        let record = ChangeRecord {
            schema_version: CURRENT_SCHEMA_VERSION,
            id: id.clone(),
            sequence,
            started_at_ms,
            recorded_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok()),
            metadata,
            shell_roots,
            checkouts,
            files,
            incomplete,
        };

        // Atomically persist the immutable record file BEFORE updating index.json.
        let record_path = self.record_path(&id);
        let record_bytes = serde_json::to_vec(&record)
            .map_err(|err| ChangeHistoryError::Storage(format!("serialize record {id}: {err}")))?;
        atomic_write(&record_path, &record_bytes)?;

        // Do not allocate even a stream for an operation that failed to persist.
        if stream != UNATTRIBUTED_STREAM {
            index
                .thread_streams
                .entry(record.metadata.thread_id.clone())
                .or_insert_with(|| stream.clone());
        }
        index.stream_next.insert(stream, next_num + 1);
        index.next_sequence = sequence + 1;
        let file_paths = record.files.iter().map(|f| f.rel_path.clone()).collect();
        let has_incomplete_coverage =
            record.incomplete.is_some() || record.files.iter().any(|f| !f.coverage.is_complete());
        let ephemeral_only = !record.files.is_empty()
            && record
                .files
                .iter()
                .all(|file| file.scope == ChangeScope::Ephemeral);
        index.entries.push(ChangeIndexEntry {
            id,
            sequence,
            thread_id: record.metadata.thread_id.clone(),
            author: record.metadata.author.clone(),
            call_id: record.metadata.call_id.clone(),
            source_kind: record.metadata.source_kind,
            created_at: record.metadata.created_at,
            exit_code: record.metadata.exit_code,
            file_paths,
            has_incomplete_coverage,
            ephemeral_only,
        });
        Ok(record)
    }

    /// List all published change index entries in capture order.
    pub fn list_entries(&self) -> Result<Vec<ChangeIndexEntry>, ChangeHistoryError> {
        let _lock = self.acquire_shared_lock()?;
        let index = self.read_index_locked()?;
        Ok(index.entries)
    }

    /// Load a single [`ChangeRecord`] by ID, verifying its presence and JSON integrity.
    pub fn get_record(&self, id: &ChangeId) -> Result<ChangeRecord, ChangeHistoryError> {
        let _lock = self.acquire_shared_lock()?;
        let index = self.read_index_locked()?;
        if !index.entries.iter().any(|entry| &entry.id == id) {
            return Err(ChangeHistoryError::UnknownChangeId(id.to_string()));
        }
        self.read_record_unlocked(id)
    }

    /// Load multiple records by IDs in capture order, failing explicitly if any ID
    /// is unknown, missing, or corrupt.
    pub fn load_records(&self, ids: &[ChangeId]) -> Result<Vec<ChangeRecord>, ChangeHistoryError> {
        if ids.is_empty() {
            return Err(ChangeHistoryError::EmptySelection);
        }
        let _lock = self.acquire_shared_lock()?;
        let index = self.read_index_locked()?;
        let known_ids: std::collections::HashSet<_> =
            index.entries.iter().map(|entry| &entry.id).collect();
        self.load_ordered_records(ids.iter().map(|id| {
            if !known_ids.contains(id) {
                return Err(ChangeHistoryError::UnknownChangeId(id.to_string()));
            }
            Ok(id)
        }))
    }

    /// Load IDs already selected from this store's index, in capture order.
    /// Records are immutable once published, but are still checked for missing
    /// and corrupt evidence when read.
    pub fn load_indexed_records(
        &self,
        ids: &[ChangeId],
    ) -> Result<Vec<ChangeRecord>, ChangeHistoryError> {
        let _lock = self.acquire_shared_lock()?;
        self.load_ordered_records(ids.iter().map(Ok))
    }

    fn load_ordered_records<'a>(
        &self,
        ids: impl Iterator<Item = Result<&'a ChangeId, ChangeHistoryError>>,
    ) -> Result<Vec<ChangeRecord>, ChangeHistoryError> {
        let mut records = ids
            .map(|id| self.read_record_unlocked(id?))
            .collect::<Result<Vec<_>, _>>()?;
        records.sort_by_key(|record| record.sequence);
        records.dedup_by(|a, b| a.id == b.id);
        Ok(records)
    }

    /// Read already-indexed IDs under one shared lock, preserving selection order
    /// and each individual result without re-reading `index.json`.
    pub fn read_selected_records<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a ChangeId>,
    ) -> Result<Vec<Result<ChangeRecord, ChangeHistoryError>>, ChangeHistoryError> {
        let mut ids = ids.into_iter().peekable();
        if ids.peek().is_none() {
            return Ok(Vec::new());
        }
        let _lock = self.acquire_shared_lock()?;
        Ok(ids.map(|id| self.read_record_unlocked(id)).collect())
    }

    /// Load records for already-known IDs under a single shared lock without re-reading
    /// `index.json`, omitting any individual record that is missing or corrupt.
    pub fn read_records_best_effort(
        &self,
        ids: &[ChangeId],
    ) -> Result<BTreeMap<ChangeId, ChangeRecord>, ChangeHistoryError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let _lock = self.acquire_shared_lock()?;
        let mut records = BTreeMap::new();
        for id in ids {
            if let Ok(record) = self.read_record_unlocked(id) {
                records.insert(id.clone(), record);
            }
        }
        Ok(records)
    }

    /// Read and integrity-check a persisted [`FileState`] back into raw bytes.
    pub fn read_file_state(
        &self,
        record_id: &ChangeId,
        state: &FileState,
    ) -> Result<FileSnapshot, ChangeHistoryError> {
        if matches!(state, FileState::Missing) {
            return Ok(FileSnapshot::Missing);
        }
        let mut bytes = Vec::new();
        self.copy_file_state(record_id, state, &mut bytes)?;
        Ok(FileSnapshot::Present(bytes))
    }

    /// Copy a present endpoint and verify its length and SHA-256 in bounded memory.
    /// A failure can follow writes. Restore into a temporary destination and only
    /// install it after success. Neither unknown nor absent endpoints carry bytes.
    pub fn copy_file_state(
        &self,
        record_id: &ChangeId,
        state: &FileState,
        destination: impl Write,
    ) -> Result<(), ChangeHistoryError> {
        self.copy_endpoint(record_id.as_str(), state, destination)
    }

    pub(crate) fn copy_endpoint(
        &self,
        id: &str,
        state: &FileState,
        destination: impl Write,
    ) -> Result<(), ChangeHistoryError> {
        let blob = state
            .blob()
            .ok_or_else(|| ChangeHistoryError::MissingEvidence {
                id: id.to_owned(),
                detail: "endpoint has no retained content".into(),
            })?;
        self.copy_verified_blob(id, blob, destination)
    }

    fn copy_verified_blob(
        &self,
        id: &str,
        (blob_hash, byte_len, is_binary): (&str, u64, bool),
        destination: impl Write,
    ) -> Result<(), ChangeHistoryError> {
        let corrupt = |detail| ChangeHistoryError::CorruptEvidence {
            id: id.to_string(),
            detail,
        };
        if !is_valid_sha256_hex(blob_hash) {
            return Err(corrupt(format!("invalid blob hash `{blob_hash}`")));
        }
        let path = self.blob_path(blob_hash);
        let mut file = File::open(&path).map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                ChangeHistoryError::MissingEvidence {
                    id: id.to_string(),
                    detail: format!("missing blob {blob_hash}"),
                }
            } else {
                ChangeHistoryError::Storage(format!(
                    "open blob {} for `{id}`: {err}",
                    path.display()
                ))
            }
        })?;
        let mut writer = BlobWriter::new(destination);
        io::copy(&mut file, &mut writer).map_err(|err| {
            ChangeHistoryError::Storage(format!("copy blob {blob_hash} for `{id}`: {err}"))
        })?;
        let info = writer.fingerprint;
        let actual = format!("{:x}", info.hash.finalize());
        if actual != blob_hash {
            return Err(corrupt(format!(
                "blob {blob_hash} checksum mismatch (got {actual})"
            )));
        }
        if info.byte_len != byte_len {
            return Err(corrupt(format!(
                "blob {blob_hash} length mismatch (expected {byte_len}, got {})",
                info.byte_len
            )));
        }
        if (info.is_binary || !info.utf8_tail.is_empty()) != is_binary {
            return Err(corrupt(format!(
                "blob {blob_hash} binary classification mismatch"
            )));
        }
        Ok(())
    }

    fn persist_snapshot(&self, snapshot: &FileSnapshot) -> Result<FileState, ChangeHistoryError> {
        match snapshot {
            FileSnapshot::Missing => Ok(FileState::Missing),
            FileSnapshot::Present(bytes) => {
                let hash = format!("{:x}", Sha256::digest(bytes));
                let path = self.blob_path(&hash);
                if !path.exists() {
                    atomic_write(&path, bytes)?;
                }
                Ok(FileState::Present {
                    blob_hash: hash,
                    byte_len: bytes.len() as u64,
                    is_binary: FileSnapshot::is_binary(bytes),
                })
            }
        }
    }

    fn read_record_unlocked(&self, id: &ChangeId) -> Result<ChangeRecord, ChangeHistoryError> {
        let path = self.record_path(id);
        let bytes = fs::read(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ChangeHistoryError::MissingEvidence {
                    id: id.to_string(),
                    detail: format!("missing record file {}", path.display()),
                }
            } else {
                ChangeHistoryError::Storage(format!("read record {}: {err}", path.display()))
            }
        })?;
        let record: ChangeRecord =
            serde_json::from_slice(&bytes).map_err(|err| ChangeHistoryError::CorruptEvidence {
                id: id.to_string(),
                detail: format!("corrupt record JSON: {err}"),
            })?;
        if &record.id != id {
            return Err(ChangeHistoryError::CorruptEvidence {
                id: id.to_string(),
                detail: format!("record ID mismatch (file holds `{}`)", record.id),
            });
        }
        Ok(record)
    }

    fn read_index_locked(&self) -> Result<StoreIndex, ChangeHistoryError> {
        let path = self.root.join(INDEX_FILE);
        match fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|err| ChangeHistoryError::CorruptEvidence {
                    id: INDEX_FILE.to_string(),
                    detail: format!("corrupt store index: {err}"),
                })
            }
            Err(err) if missing_entry(&path, &err) => Ok(StoreIndex::new()),
            Err(err) => Err(ChangeHistoryError::Storage(format!(
                "read index {}: {err}",
                path.display()
            ))),
        }
    }

    fn write_index_locked(&self, index: &StoreIndex) -> Result<(), ChangeHistoryError> {
        let path = self.root.join(INDEX_FILE);
        let bytes = serde_json::to_vec(index)
            .map_err(|err| ChangeHistoryError::Storage(format!("serialize index: {err}")))?;
        atomic_write(&path, &bytes)
    }

    fn acquire_exclusive_lock(&self) -> Result<File, ChangeHistoryError> {
        let lock_file = self.open_lock_file()?;
        lock_file
            .lock()
            .map_err(|err| ChangeHistoryError::Storage(format!("lock store exclusively: {err}")))?;
        Ok(lock_file)
    }

    fn acquire_shared_lock(&self) -> Result<File, ChangeHistoryError> {
        let lock_file = self.open_lock_file()?;
        lock_file
            .lock_shared()
            .map_err(|err| ChangeHistoryError::Storage(format!("lock store shared: {err}")))?;
        Ok(lock_file)
    }

    fn open_lock_file(&self) -> Result<File, ChangeHistoryError> {
        let path = self.root.join(LOCK_FILE);
        OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|err| {
                ChangeHistoryError::Storage(format!("open lock file {}: {err}", path.display()))
            })
    }

    pub(crate) fn blob_path(&self, hash: &str) -> PathBuf {
        self.root.join(BLOBS_DIR).join(hash)
    }

    fn record_path(&self, id: &ChangeId) -> PathBuf {
        self.root.join(RECORDS_DIR).join(format!("{id}.json"))
    }
}

/// Streaming receiver for an endpoint. Dropping it before `finish` discards the
/// temporary file. A finished blob still needs a record before it has a change ID.
pub struct StagedBlobWriter {
    entry: EntryKind,
    writer: BlobWriter<tempfile::NamedTempFile>,
}

impl Write for StagedBlobWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writer.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl StagedBlobWriter {
    pub fn finish(self) -> Result<FileState, ChangeHistoryError> {
        let BlobWriter {
            output: tmp,
            fingerprint,
        } = self.writer;
        let byte_len = fingerprint.byte_len;
        validate_entry_length(Some(&self.entry), byte_len)?;
        let is_binary = fingerprint.is_binary || !fingerprint.utf8_tail.is_empty();
        let blob_hash = format!("{:x}", fingerprint.hash.finalize());
        let path = tmp.path().with_file_name(&blob_hash);
        if !path.exists() {
            tmp.as_file().sync_all().map_err(|err| {
                ChangeHistoryError::Storage(format!("sync staged blob {blob_hash}: {err}"))
            })?;
            tmp.persist(&path).map_err(|err| {
                ChangeHistoryError::Storage(format!(
                    "persist staged blob {blob_hash}: {}",
                    err.error
                ))
            })?;
        }
        Ok(FileState::Entry {
            entry: self.entry,
            blob_hash,
            byte_len,
            is_binary,
        })
    }
}

fn missing_entry(path: &Path, err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
        && fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn validate_entry_length(
    entry: Option<&EntryKind>,
    byte_len: u64,
) -> Result<(), ChangeHistoryError> {
    if matches!(entry, Some(EntryKind::Directory { .. })) && byte_len != 0 {
        return Err(ChangeHistoryError::Storage(
            "directory endpoint has content".into(),
        ));
    }
    Ok(())
}

struct BlobWriter<W> {
    output: W,
    fingerprint: BlobFingerprint,
}

impl<W: Write> BlobWriter<W> {
    fn new(output: W) -> Self {
        Self {
            output,
            fingerprint: BlobFingerprint::default(),
        }
    }
}

impl<W: Write> Write for BlobWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.output.write(bytes)?;
        self.fingerprint.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[derive(Default)]
struct BlobFingerprint {
    hash: Sha256,
    byte_len: u64,
    is_binary: bool,
    utf8_tail: Vec<u8>,
}

impl BlobFingerprint {
    fn update(&mut self, mut bytes: &[u8]) {
        self.hash.update(bytes);
        let sniff = (FileSnapshot::BINARY_SNIFF_LEN as u64).saturating_sub(self.byte_len) as usize;
        self.byte_len += bytes.len() as u64;
        self.is_binary |= bytes[..sniff.min(bytes.len())].contains(&0);
        if self.is_binary {
            return;
        }
        // Finish at most one code point split across writes before validating the
        // remainder in place, even when a producer writes a very large chunk.
        if let Some(first) = self.utf8_tail.first() {
            let needed = first.leading_ones() as usize - self.utf8_tail.len();
            let (continuation, rest) = bytes.split_at(needed.min(bytes.len()));
            self.utf8_tail.extend_from_slice(continuation);
            if continuation.len() != needed {
                return;
            }
            if std::str::from_utf8(&self.utf8_tail).is_err() {
                self.is_binary = true;
                return;
            }
            self.utf8_tail.clear();
            bytes = rest;
        }
        if let Err(err) = std::str::from_utf8(bytes) {
            if err.error_len().is_some() {
                self.is_binary = true;
            } else {
                self.utf8_tail
                    .extend_from_slice(&bytes[err.valid_up_to()..]);
            }
        }
    }
}

pub(crate) fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), ChangeHistoryError> {
    let parent = path.parent().ok_or_else(|| {
        ChangeHistoryError::Storage(format!("no parent directory for {}", path.display()))
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|err| {
        ChangeHistoryError::Storage(format!("create temp file in {}: {err}", parent.display()))
    })?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|err| {
            ChangeHistoryError::Storage(format!("write temp file for {}: {err}", path.display()))
        })?;
    tmp.persist(path).map_err(|err| {
        ChangeHistoryError::Storage(format!("persist {}: {}", path.display(), err.error))
    })?;
    Ok(())
}
