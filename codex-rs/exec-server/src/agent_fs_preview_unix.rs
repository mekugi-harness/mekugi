use std::fs;
use std::io;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;

use codex_file_system::PreviewEntry;
use codex_file_system::PreviewEntryKind;
use codex_file_system::PreviewEntryRequest;
use codex_utils_path_uri::PathUri;
use rustix::fs::Access;
use rustix::fs::AtFlags;
use rustix::fs::CWD;
use rustix::fs::Dir;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::StatVfsMountFlags;
use rustix::fs::accessat;
use rustix::fs::open;
use rustix::fs::statvfs;

use crate::agent_fs_rm::ProtectedHome;

const MAX_CHILDREN: usize = 4096;

// Reads are capped even for pseudo-files whose reported length is zero.
fn bounded_bytes(file: fs::File, budget: usize) -> io::Result<Vec<u8>> {
    let size = file.metadata()?.len();
    if size > budget as u64 {
        return Err(io::Error::other("preview byte budget exceeded"));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(budget as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > budget {
        return Err(io::Error::other("preview byte budget exceeded"));
    }
    Ok(bytes)
}

/// The overlay may already have created a missing ancestor. Resolve only the
/// real prefix, and let the overlay verify the rest of the lookup.
fn entry_path(operand: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut parent = operand.parent().unwrap_or(operand);
    loop {
        match fs::canonicalize(parent) {
            Ok(real) => return Some((real.join(operand.strip_prefix(parent).ok()?), real)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                parent = parent.parent()?;
            }
            Err(_) => return None,
        }
    }
}

fn directory_children(
    path: &Path,
    expected: &fs::Metadata,
    mut budget: usize,
) -> Option<Vec<String>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = fs::File::from(open(path, flags, Mode::empty()).ok()?);
    let actual = directory.metadata().ok()?;
    if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
        return None;
    }
    let mut names = Vec::new();
    for entry in Dir::new(directory).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_str().ok()?;
        if matches!(name, "." | "..") {
            continue;
        }
        budget = budget.checked_sub(name.len() + size_of::<String>())?;
        if names.len() == MAX_CHILDREN {
            return None;
        }
        names.push(name.to_owned());
    }
    Some(names)
}

pub(crate) fn observe(
    request: PreviewEntryRequest,
    home: Option<ProtectedHome>,
    session_tmp: Option<PathBuf>,
) -> Option<PreviewEntry> {
    let sandbox = &request.sandbox;
    let cwd = sandbox.cwd.to_abs_path().ok()?;
    let operand = crate::agent_fs_ops::resolve(cwd.as_path(), &request.path);
    if operand
        .components()
        .any(|c| c == std::path::Component::ParentDir)
        || operand.as_os_str().is_empty()
    {
        return None; // Replay resolves these components in its own overlay.
    }
    let (path, parent) = entry_path(&operand)?;
    let policy = sandbox.permissions.file_system_sandbox_policy();
    let context = sandbox.policy_context();
    let uri = PathUri::from_host_native_path(&path).ok()?;
    // The helper runs on the executor. Match trusted system aliases in its
    // native namespace, including a /var workspace reached under /private.
    let matching = policy.prepare_local_matching(&context).ok()?;
    if matching.is_read_denied(&uri).ok()? {
        return None;
    }
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let kind = match &meta {
        Some(meta) if meta.is_dir() => PreviewEntryKind::Directory,
        Some(meta) if meta.is_file() => PreviewEntryKind::File,
        Some(meta) if meta.is_symlink() => PreviewEntryKind::Symlink,
        Some(_) => return None,
        None => PreviewEntryKind::Missing,
    };
    // A sandbox may mask denied entries with empty files or hide them entirely.
    // Only ancestor directories used for traversal may bypass the read check.
    if !matching.resolve_access(&uri).can_read()
        && !(kind == PreviewEntryKind::Directory && !request.contents)
    {
        return None;
    }
    let policy_write = matching.can_write_path(&uri).ok()?;
    let parent_meta = fs::metadata(&parent).ok()?;
    let dir_access = Access::WRITE_OK | Access::EXEC_OK;
    let access = |path: &Path, mode| accessat(CWD, path, mode, AtFlags::EACCESS).is_ok();
    let uid = rustix::process::geteuid().as_raw();
    let owns = |meta: &fs::Metadata| uid == 0 || uid == meta.uid();
    // The kernel rejects renaming or unlinking a mounted file or directory,
    // even on a writable same-device bind mount.
    #[cfg(target_os = "linux")]
    let movable = meta.is_none()
        || rustix::fs::statx(
            CWD,
            &path,
            AtFlags::SYMLINK_NOFOLLOW,
            rustix::fs::StatxFlags::BASIC_STATS,
        )
        .is_ok_and(|entry| {
            let root = rustix::fs::StatxAttributes::MOUNT_ROOT;
            entry.stx_attributes_mask.contains(root) && !entry.stx_attributes.contains(root)
        });
    #[cfg(target_vendor = "apple")]
    let movable = matches!(kind, PreviewEntryKind::Missing | PreviewEntryKind::Symlink)
        || rustix::fs::statfs(&parent)
            .and_then(|parent_fs| {
                rustix::fs::statfs(&path)
                    .map(|entry_fs| parent_fs.f_mntonname == entry_fs.f_mntonname)
            })
            .unwrap_or(false);
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    let movable = meta
        .as_ref()
        .is_none_or(|entry| entry.dev() == parent_meta.dev());
    let entry_writable = policy_write
        && movable
        && path.parent().is_some()
        && parent_meta.is_dir()
        && access(&parent, dir_access)
        && (parent_meta.mode() & 0o1000 == 0
            || owns(&parent_meta)
            || meta.as_ref().is_none_or(owns));
    let writable = match kind {
        PreviewEntryKind::Missing | PreviewEntryKind::Symlink => entry_writable,
        PreviewEntryKind::File => policy_write && access(&path, Access::WRITE_OK),
        PreviewEntryKind::Directory => policy_write && access(&path, dir_access),
    };
    let chmodable = policy_write
        && meta.as_ref().is_some_and(owns)
        && kind != PreviewEntryKind::Symlink
        && statvfs(&path).is_ok_and(|stat| !stat.f_flag.contains(StatVfsMountFlags::RDONLY));
    let local_tree = kind == PreviewEntryKind::Directory
        && home.is_some_and(|home| {
            crate::agent_fs_rm::preview_local_tree(
                cwd.as_path(),
                session_tmp.as_deref(),
                &path,
                &home,
            )
        });
    let budget = request
        .max_bytes
        .min(codex_file_system::MAX_WALK_RESPONSE_BYTES);
    let mut bytes = None;
    let mut children = None;
    let mut link = None;
    match kind {
        PreviewEntryKind::File if request.contents => {
            let file = crate::no_follow::open_file(&path).ok()?;
            let opened = file.metadata().ok()?;
            let observed = meta.as_ref()?;
            if (opened.dev(), opened.ino()) != (observed.dev(), observed.ino()) {
                return None;
            }
            bytes = Some(bounded_bytes(file, budget).ok()?.into());
        }
        PreviewEntryKind::Directory if request.contents => {
            children = Some(directory_children(&path, meta.as_ref()?, budget)?.into());
        }
        PreviewEntryKind::Symlink if request.contents => {
            let target = fs::read_link(&path)
                .ok()?
                .into_os_string()
                .into_string()
                .ok()?;
            if target.len() > budget {
                return None;
            }
            link = Some(target);
        }
        _ => {}
    }
    // This helper serves one observation and creates no entries. Query the
    // inherited umask without changing the controller or another helper.
    let mask = rustix::process::umask(Mode::all());
    rustix::process::umask(mask);
    Some(PreviewEntry {
        kind,
        mode: meta.as_ref().map_or(0, |meta| meta.mode() & 0o7777),
        size: meta.as_ref().map_or(0, fs::Metadata::len),
        identity: meta.as_ref().map(|meta| (meta.dev(), meta.ino())),
        writable,
        entry_writable,
        chmodable,
        local_tree,
        bytes,
        children,
        link,
        #[allow(clippy::useless_conversion)] // mode_t is u16 on macOS and u32 on Linux.
        default_file_mode: u32::from(0o666 & !mask.bits()),
        #[allow(clippy::useless_conversion)] // mode_t is u16 on macOS and u32 on Linux.
        default_dir_mode: u32::from(0o777 & !mask.bits()),
    })
}
