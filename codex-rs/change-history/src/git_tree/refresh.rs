//! Refresh a private Git index under the snapshot lock. Always enumerate
//! the workspace: the index can prove a stat hit, never path existence.
use std::fs;
use std::fs::File;
use std::io;
use std::io::Read;
use std::path::Path;

use gix_index::entry::Mode;
use gix_index::entry::Stat;
use gix_index::fs::Metadata;
use gix_index::hash::ObjectId;
use gix_object::Kind;
use gix_object::Write;
use gix_object::bstr::ByteSlice;
use gix_odb::loose::Store;

use super::checked;
use super::invalid;
use super::private_git;

pub(super) const HASH: gix_index::hash::Kind = gix_index::hash::Kind::Sha1;

pub(super) struct Refresh {
    previous: gix_index::File,
    next: gix_index::State,
    objects: Store,
    dirty: bool,
    buffer: Vec<u8>,
}

impl Refresh {
    pub(super) fn open(repo: &Path) -> io::Result<Self> {
        let previous = gix_index::File::at_or_default(
            repo.join("index"),
            HASH,
            /*skip_hash*/ false,
            Default::default(),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            previous,
            next: gix_index::State::new(HASH),
            objects: Store::at(repo.join("objects"), HASH),
            dirty: false,
            buffer: Vec::new(),
        })
    }

    pub(super) fn add(&mut self, root: &Path, absolute: &Path) -> io::Result<()> {
        let relative = absolute.strip_prefix(root).map_err(io::Error::other)?;
        #[cfg(windows)]
        let relative = std::path::PathBuf::from(
            relative
                .to_str()
                .ok_or_else(|| invalid("invalid index path"))?
                .replace('\\', "/"),
        );
        let name = relative.as_os_str().as_encoded_bytes().as_bstr();
        let metadata = Metadata::from_path_no_follow(absolute)?;
        let stat = Stat::from_fs(&metadata).map_err(io::Error::other)?;
        let mode = if metadata.is_symlink() {
            Mode::SYMLINK
        } else if !metadata.is_file() {
            return Err(invalid("file type changed during scan"));
        } else if metadata.is_executable() {
            Mode::FILE_EXECUTABLE
        } else {
            Mode::FILE
        };
        let old = self.previous.entry_by_path(name);
        // Use the actual index mtime, not the current wall clock. Even
        // identical stats can hide a same-tick rewrite. Git's size field
        // also truncates above 4 GiB, so never trust those hits.
        let stamp = self.previous.timestamp();
        let stable = |t: gix_index::entry::stat::Time| {
            t.secs != 0
                && (i64::from(t.secs) < stamp.unix_seconds()
                    || (i64::from(t.secs) == stamp.unix_seconds()
                        && t.nsecs != 0
                        && t.nsecs < stamp.nanoseconds()))
        };
        let id = if let Some(old) = old
            && old.mode == mode
            && stat == old.stat
            && metadata.len() <= u64::from(u32::MAX)
            && stable(stat.mtime)
            && stable(stat.ctime)
        {
            old.id
        } else {
            let id = capture(&self.objects, absolute, &metadata, &mut self.buffer)?;
            if old.is_none_or(|entry| entry.id != id || entry.mode != mode || entry.stat != stat) {
                self.dirty = true;
            }
            id
        };
        // Only direct read_dir names under the admitted root, with no
        // gitlinks or staged conflicts. Sort before writing or lookup.
        self.next
            .dangerously_push_entry(stat, id, gix_index::entry::Flags::empty(), mode, name);
        Ok(())
    }

    pub(super) fn finish(mut self, repo: &Path) -> io::Result<ObjectId> {
        let count = self.next.entries().len();
        if !self.dirty
            && self.previous.entries().len() == count
            && let Some(tree) = self.previous.tree()
            && tree.num_entries.map(|n| n as usize) == Some(count)
            && self.objects.contains(&tree.id)
        {
            return Ok(tree.id);
        }
        // Fresh state intentionally drops the prior TREE extension.
        // Let Git publish a new cache-tree in the same checksummed index.
        self.next.sort_entries();
        let mut index = gix_index::File::from_state(self.next, self.previous.path());
        index.write(Default::default()).map_err(io::Error::other)?;
        let raw = checked(private_git(repo).arg("write-tree"))?;
        ObjectId::from_hex(raw.trim_ascii()).map_err(io::Error::other)
    }
}

fn capture(
    objects: &Store,
    path: &Path,
    metadata: &Metadata,
    buffer: &mut Vec<u8>,
) -> io::Result<ObjectId> {
    if metadata.is_symlink() {
        return save(objects, fs::read_link(path)?.as_os_str().as_encoded_bytes());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let opened = Metadata::from_file(&file)?;
    let size = metadata.len();
    if !opened.is_file()
        || opened.dev() != metadata.dev()
        || opened.ino() != metadata.ino()
        || opened.len() != size
    {
        return Err(invalid("file changed during open"));
    }
    let id = if size <= 256 * 1024 {
        buffer.clear();
        (&mut file).take(size + 1).read_to_end(buffer)?;
        if buffer.len() as u64 != size {
            return Err(invalid("file changed during read"));
        }
        save(objects, buffer)?
    } else {
        let mut bytes = (&mut file).take(size);
        let id = objects
            .write_stream(Kind::Blob, size, &mut bytes)
            .map_err(io::Error::other)?;
        if bytes.limit() != 0 {
            return Err(invalid("truncated workspace file"));
        }
        id
    };
    let after = Metadata::from_file(&file)?;
    if after.len() != size
        || after.modified() != metadata.modified()
        || after.created() != metadata.created()
    {
        return Err(invalid("file changed during read"));
    }
    Ok(id)
}

fn save(objects: &Store, bytes: &[u8]) -> io::Result<ObjectId> {
    let id = gix_object::compute_hash(HASH, Kind::Blob, bytes).map_err(io::Error::other)?;
    if objects.contains(&id) {
        return Ok(id);
    }
    objects
        .write_buf_with_known_id(Kind::Blob, bytes, id)
        .map_err(io::Error::other)
}
