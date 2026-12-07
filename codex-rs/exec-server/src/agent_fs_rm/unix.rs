use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::AsFd;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::path::PathBuf;

use rustix::fs::AtFlags;
use rustix::fs::CWD;
use rustix::fs::Dir;
use rustix::fs::FileType;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::Stat;
use rustix::fs::fstat;
use rustix::fs::openat;
use rustix::fs::statat;
use rustix::fs::unlinkat;
use rustix::io::Errno;

use super::Removal;
use super::RemovalRoots;
use crate::agent_fs_error::Failure;
use serde::Deserialize;
use serde::Serialize;

#[derive(Debug)]
pub(crate) struct PreparedTree {
    operand: PathBuf,
    authored: String,
    canonical: PathBuf,
    parent: OwnedFd,
    name: OsString,
    directory: OwnedFd,
}

fn open_directory(at: impl AsFd, name: &OsStr, flags: OFlags) -> io::Result<OwnedFd> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let access = OFlags::PATH;
    #[cfg(target_vendor = "apple")]
    let access = OFlags::from_bits_retain(libc::O_SEARCH as u32);
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let access = OFlags::RDONLY;
    Ok(openat(
        at,
        name,
        access | flags | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?)
}

#[cfg(target_os = "linux")]
fn mount_id(directory: &OwnedFd) -> io::Result<u64> {
    use rustix::fs::StatxFlags;
    use rustix::fs::statx;
    use std::os::fd::AsRawFd;

    if let Ok(stat) = statx(directory, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID)
        && stat.stx_mask & StatxFlags::MNT_ID.bits() != 0
    {
        return Ok(stat.stx_mnt_id);
    }
    let fdinfo = fs::read_to_string(format!("/proc/self/fdinfo/{}", directory.as_raw_fd()))?;
    fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
        .ok_or_else(|| io::Error::other("cannot identify directory mount"))
}

#[cfg(target_vendor = "apple")]
fn mount_id(directory: &OwnedFd) -> io::Result<libc::fsid_t> {
    Ok(rustix::fs::fstatfs(directory)?.f_fsid)
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn mount_id(_directory: &OwnedFd) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

fn same_object(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

fn verify_directory(expected: &OwnedFd, current: &OwnedFd) -> io::Result<()> {
    if same_object(&fstat(expected)?, &fstat(current)?) && mount_id(expected)? == mount_id(current)?
    {
        Ok(())
    } else {
        Err(Errno::STALE.into())
    }
}

// The operand can end in "/", "." or "..". Path::file_name/parent would
// silently change which entry the kernel sees for rmdir.
fn split_operand(path: &Path) -> (&OsStr, &OsStr) {
    let bytes = path.as_os_str().as_bytes();
    let end = bytes.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let start = bytes[..end]
        .iter()
        .rposition(|&b| b == b'/')
        .map_or(0, |i| i + 1);
    (
        OsStr::from_bytes(&bytes[..start]),
        OsStr::from_bytes(&bytes[start..]),
    )
}

/// Identities acquired outside the helper namespace. A mask over home must
/// neither authorize removing the real home via a bind, nor forbid a local
/// removal just because the helper cannot see the home pathname.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProtectedHome {
    canonical: Vec<u8>,
    ancestors: Vec<(libc::dev_t, libc::ino_t)>,
    #[cfg(target_os = "linux")]
    mount: u64,
    #[cfg(target_os = "linux")]
    device: Vec<u8>,
    #[cfg(target_os = "linux")]
    backing_path: Vec<u8>,
}

impl ProtectedHome {
    pub(crate) fn capture(home: &Path) -> io::Result<Self> {
        let canonical = fs::canonicalize(home)?;
        let directory = open_directory(CWD, canonical.as_os_str(), OFlags::NOFOLLOW)?;
        let stat = fstat(&directory)?;
        let mut ancestors = vec![(stat.st_dev, stat.st_ino)];
        for path in canonical.ancestors().skip(1) {
            let stat = fstat(open_directory(CWD, path.as_os_str(), OFlags::NOFOLLOW)?)?;
            ancestors.push((stat.st_dev, stat.st_ino));
        }
        #[cfg(target_os = "linux")]
        let (mount, device, backing_path) = {
            let mount = mount_id(&directory)?;
            let mounts = fs::read("/proc/self/mountinfo")?;
            let (device, path) = backing_path(&mounts, mount, &canonical)?;
            (mount, device.to_vec(), path.as_os_str().as_bytes().to_vec())
        };
        Ok(Self {
            canonical: canonical.as_os_str().as_bytes().to_vec(),
            ancestors,
            #[cfg(target_os = "linux")]
            mount,
            #[cfg(target_os = "linux")]
            device,
            #[cfg(target_os = "linux")]
            backing_path,
        })
    }

    fn protected() -> io::Error {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot remove the filesystem root, home, or a directory containing home",
        )
    }

    fn check_identity(&self, target: &Stat, canonical: &Path) -> io::Result<()> {
        if Path::new(OsStr::from_bytes(&self.canonical)).starts_with(canonical)
            || self.ancestors.contains(&(target.st_dev, target.st_ino))
        {
            return Err(Self::protected());
        }
        Ok(())
    }

    fn check(&self, directory: &OwnedFd, canonical: &Path) -> io::Result<()> {
        let target = fstat(directory)?;
        self.check_identity(&target, canonical)?;
        #[cfg(target_os = "linux")]
        {
            // Restricted-read helpers may also have a synthetic namespace root.
            let root = fstat(open_directory(CWD, OsStr::new("/"), OFlags::NOFOLLOW)?)?;
            if same_object(&target, &root) {
                return Err(Self::protected());
            }
            let target_mount = mount_id(directory)?;
            if self.mount != target_mount {
                // A bind of a subtree can omit a physical ancestor of home
                // from its namespace pathname.
                let mounts = fs::read("/proc/self/mountinfo")?;
                let (device, path) = backing_path(&mounts, target_mount, canonical)?;
                if self.device == device
                    && Path::new(OsStr::from_bytes(&self.backing_path)).starts_with(path)
                {
                    return Err(Self::protected());
                }
            }
        }
        Ok(())
    }
}

// Compare backing locations in mountinfo's own encoding, including paths
// containing non-UTF-8 bytes. Mount IDs select the pinned mount, not the
// first textual mountpoint that happens to match a prefix.
#[cfg(target_os = "linux")]
fn backing_path<'a>(
    mounts: &'a [u8],
    id: u64,
    canonical: &Path,
) -> io::Result<(&'a [u8], PathBuf)> {
    let invalid = || io::Error::other("cannot establish the backing location of a directory");
    let id = id.to_string();
    let mut fields = mounts
        .split(|&b| b == b'\n')
        .map(|line| line.split(|&b| b == b' '))
        .find(|fields| fields.clone().next() == Some(id.as_bytes()))
        .ok_or_else(invalid)?;
    let device = fields.nth(2).ok_or_else(invalid)?;
    let root = Path::new(OsStr::from_bytes(fields.next().ok_or_else(invalid)?));
    let mountpoint = Path::new(OsStr::from_bytes(fields.next().ok_or_else(invalid)?));
    if !root.is_absolute() || !mountpoint.is_absolute() {
        return Err(invalid());
    }
    let mut encoded = Vec::new();
    for byte in canonical.as_os_str().as_bytes() {
        match byte {
            b' ' => encoded.extend(br"\040"),
            b'\t' => encoded.extend(br"\011"),
            b'\n' => encoded.extend(br"\012"),
            b'\\' => encoded.extend(br"\134"),
            other => encoded.push(*other),
        }
    }
    let path = Path::new(OsStr::from_bytes(&encoded));
    Ok((
        device,
        root.join(path.strip_prefix(mountpoint).map_err(|_| invalid())?),
    ))
}

fn is_local(root: &Path, canonical: &Path, directory: &OwnedFd) -> io::Result<bool> {
    let root_fd = open_directory(CWD, root.as_os_str(), OFlags::empty())?;
    let root_path = fs::canonicalize(root)?;
    let Ok(relative) = canonical.strip_prefix(root_path) else {
        return Ok(false);
    };
    // A symlink introduced after canonicalization must not confer a local
    // exemption. Only descend from the pinned local root.
    let root_mount = mount_id(&root_fd)?;
    let mut candidate = root_fd;
    for component in relative.iter() {
        candidate = open_directory(&candidate, component, OFlags::NOFOLLOW)?;
        if mount_id(&candidate)? != root_mount {
            return Ok(false);
        }
    }
    Ok(root_mount == mount_id(directory)? && same_object(&fstat(&candidate)?, &fstat(directory)?))
}

/// Read-only classification for replay. A session temp exemption isn't inferred
/// from the environment of the helper.
pub(crate) fn preview_local_tree(
    cwd: &Path,
    session_tmp: Option<&Path>,
    path: &Path,
    home: &ProtectedHome,
) -> bool {
    let Ok(directory) = open_directory(CWD, path.as_os_str(), OFlags::NOFOLLOW) else {
        return false;
    };
    home.check(&directory, path).is_ok()
        && std::iter::once(cwd)
            .chain(session_tmp)
            .any(|root| is_local(root, path, &directory).unwrap_or(false))
}

pub(crate) fn prepare(
    cwd: &Path,
    roots: Option<&RemovalRoots>,
    path: &str,
    recursive: bool,
    force: bool,
    before: impl FnOnce(),
) -> Result<Removal, Failure> {
    let operand = if path.is_empty() {
        PathBuf::new()
    } else {
        cwd.join(path)
    };
    match fs::symlink_metadata(&operand) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && force => return Ok(Removal::Done),
        Err(e) => return Err(Failure::at(e, "lstat", Some(path), None)),
        Ok(metadata) if !metadata.is_dir() => {
            before();
            match fs::remove_file(operand) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Failure::at(e, "unlink", Some(path), None)),
            }
            return Ok(Removal::Done);
        }
        Ok(_) if !recursive => return Err(Failure::at(Errno::ISDIR, "rm", Some(path), None)),
        Ok(_) => {}
    }
    let roots = roots.ok_or_else(|| io::Error::other("missing recursive removal roots"))?;
    let home = roots.home.as_ref().map_err(|reason| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("cannot establish executor home: {reason}"),
        )
    })?;
    let canonical = fs::canonicalize(&operand)?;
    let (parent, name) = split_operand(&operand);
    if parent.is_empty() {
        // An all-slashes absolute operand is the namespace root.
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot remove the filesystem root",
        )
        .into());
    }
    let parent = open_directory(CWD, parent, OFlags::empty())?;
    let directory = match open_directory(&parent, name, OFlags::NOFOLLOW) {
        Ok(directory) => directory,
        #[cfg(target_vendor = "apple")]
        Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
            // O_SEARCH requires search permission on Darwin. An empty
            // directory needs only its parent's permission for rmdir.
            // Without a directory handle we can neither traverse nor review.
            let name = bare_name(name);
            let target = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(target.st_mode) != FileType::Directory
                || !same_object(
                    &target,
                    &statat(CWD, &canonical, AtFlags::SYMLINK_NOFOLLOW)?,
                )
            {
                return Err(e.into());
            }
            home.check_identity(&target, &canonical)?;
            let same_mount = rustix::fs::statfs(&canonical)?.f_fsid == mount_id(&parent)?;
            let local = [cwd, roots.session_tmp.as_path()].into_iter().any(|root| {
                fs::canonicalize(root).is_ok_and(|root_path| root_path == canonical)
                    || same_mount
                        && canonical
                            .parent()
                            .is_some_and(|path| is_local(root, path, &parent).unwrap_or(false))
            });
            if !local {
                return Err(e.into());
            }
            before();
            remove_unsearchable(&parent, name, &target, path.as_bytes())?;
            return Ok(Removal::Done);
        }
        Err(e) => return Err(e.into()),
    };
    let local = [cwd, roots.session_tmp.as_path()]
        .into_iter()
        .any(|root| is_local(root, &canonical, &directory).unwrap_or(false));
    let tree = PreparedTree {
        name: name.to_owned(),
        authored: path.to_owned(),
        operand,
        canonical,
        parent,
        directory,
    };
    if local {
        tree.remove(home, before)?;
        Ok(Removal::Done)
    } else {
        tree.verify(home)?;
        Ok(Removal::Review {
            path: tree.canonical.clone(),
            tree,
        })
    }
}

impl PreparedTree {
    fn verify_names(&self) -> io::Result<()> {
        for path in [&self.operand, &self.canonical] {
            verify_directory(
                &self.directory,
                &open_directory(CWD, path.as_os_str(), OFlags::NOFOLLOW)?,
            )?;
        }
        Ok(())
    }

    fn verify(&self, home: &ProtectedHome) -> io::Result<()> {
        self.verify_names()?;
        home.check(&self.directory, &self.canonical)
    }

    pub(crate) fn remove(self, home: &ProtectedHome, before: impl FnOnce()) -> Result<(), Failure> {
        self.verify(home)?;
        // A trailing slash forces even NOFOLLOW lookups to resolve a link.
        // Keep it for admission above, but never pass it to a mutating call:
        // Darwin's rmdir("link/") can remove the target directory itself.
        let name = bare_name(&self.name);
        if name != self.name {
            let entry = statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(entry.st_mode) == FileType::Symlink {
                return Ok(());
            }
        }
        before();
        // Node appends "/" and raw entry names to the original operand,
        // even if it already ends in "/". Retain one spelling for the stack.
        let mut spelling = self.authored.as_bytes().to_vec();
        let Some(root) = Frame::begin(
            &self.parent,
            name,
            rustix::io::dup(&self.directory)?,
            &spelling,
        )?
        else {
            return Ok(());
        };
        // Use the heap for traversal depth, not a Rust stack frame per directory.
        let mut stack = vec![root];
        while let Some(current) = stack.last_mut() {
            if let Some(name) = current.children.next() {
                spelling.truncate(current.path_bytes);
                spelling.push(b'/');
                spelling.extend_from_slice(name.as_bytes());
                match remove_child(&current.directory, &name, &spelling) {
                    Ok(Some(child)) => stack.push(child),
                    Ok(None) => {}
                    Err(e) if e.source.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        current.error.get_or_insert(e);
                    }
                }
                continue;
            }
            let Some(done) = stack.pop() else {
                break;
            };
            spelling.truncate(done.path_bytes);
            if let Some(parent) = stack.last_mut() {
                if let Err(e) = done.finish(&parent.directory, &spelling)
                    && e.source.kind() != io::ErrorKind::NotFound
                {
                    parent.error.get_or_insert(e);
                }
            } else {
                if let Some(error) = done.error {
                    return Err(error);
                }
                // A spelling such as "child/.." disappears if this walk
                // removes child. Node then has no final name to unlink.
                if Path::new(&self.name).components().next()
                    == Some(std::path::Component::ParentDir)
                    && fs::symlink_metadata(&self.operand)
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                {
                    return Ok(());
                }
                self.verify_names()?;
                return done.finish(&self.parent, &spelling);
            }
        }
        unreachable!("the root frame returns its result")
    }
}

struct Frame {
    directory: OwnedFd,
    path_bytes: usize,
    name: OsString,
    children: std::vec::IntoIter<OsString>,
    error: Option<Failure>,
}

impl Frame {
    fn begin(
        parent: &OwnedFd,
        name: &OsStr,
        directory: OwnedFd,
        spelling: &[u8],
    ) -> Result<Option<Self>, Failure> {
        verify_directory(&directory, &open_directory(parent, name, OFlags::NOFOLLOW)?)?;
        match unlinkat(parent, name, AtFlags::REMOVEDIR) {
            Ok(()) => return Ok(None),
            Err(e @ (Errno::NOTEMPTY | Errno::EXIST | Errno::PERM)) => {
                if mount_id(parent)? != mount_id(&directory)? {
                    return Err(removal_error(e, "rmdir", spelling));
                }
            }
            Err(e) => return Err(removal_error(e, "rmdir", spelling)),
        }
        let scandir = |err| removal_error(err, "scandir", spelling);
        let listing = openat(
            &directory,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(scandir)?;
        let mut children = Vec::new();
        for entry in Dir::new(listing).map_err(scandir)? {
            let entry = entry.map_err(scandir)?;
            let bytes = entry.file_name().to_bytes();
            if bytes != b"." && bytes != b".." {
                children.push(OsStr::from_bytes(bytes).to_owned());
            }
        }
        Ok(Some(Self {
            directory,
            path_bytes: spelling.len(),
            name: name.to_owned(),
            children: children.into_iter(),
            error: None,
        }))
    }

    fn finish(self, parent: &OwnedFd, spelling: &[u8]) -> Result<(), Failure> {
        if let Some(e) = self.error {
            return Err(e);
        }
        verify_directory(
            &self.directory,
            &open_directory(parent, &self.name, OFlags::NOFOLLOW)?,
        )?;
        unlinkat(parent, self.name, AtFlags::REMOVEDIR)
            .map_err(|e| removal_error(e, "rmdir", spelling))
    }
}

fn removal_error(errno: Errno, syscall: &'static str, spelling: &[u8]) -> Failure {
    Failure::at(
        errno,
        syscall,
        Some(&String::from_utf8_lossy(spelling)),
        None,
    )
}

fn bare_name(name: &OsStr) -> &OsStr {
    let bytes = name.as_bytes();
    let end = bytes.iter().position(|&b| b == b'/').unwrap_or(bytes.len());
    OsStr::from_bytes(&bytes[..end])
}

#[cfg(target_vendor = "apple")]
fn remove_unsearchable(
    parent: &OwnedFd,
    name: &OsStr,
    expected: &Stat,
    spelling: &[u8],
) -> Result<(), Failure> {
    if !same_object(expected, &statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?) {
        return Err(Errno::STALE.into());
    }
    match unlinkat(parent, name, AtFlags::REMOVEDIR) {
        Ok(()) => Ok(()),
        Err(Errno::NOTEMPTY | Errno::EXIST) => {
            Err(removal_error(Errno::ACCESS, "scandir", spelling))
        }
        Err(e) => Err(removal_error(e, "rmdir", spelling)),
    }
}

fn remove_child(parent: &OwnedFd, name: &OsStr, spelling: &[u8]) -> Result<Option<Frame>, Failure> {
    // Node appends each raw entry name to the original operand. An at-fd
    // call would otherwise delete a child beyond the OS pathname limit.
    if spelling.len() >= libc::PATH_MAX as usize {
        return Err(removal_error(Errno::NAMETOOLONG, "unlink", spelling));
    }
    let stat = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|e| removal_error(e, "unlink", spelling))?;
    if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        let directory = match open_directory(parent, name, OFlags::NOFOLLOW) {
            Ok(directory) => directory,
            #[cfg(target_vendor = "apple")]
            Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
                remove_unsearchable(parent, name, &stat, spelling)?;
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        if !same_object(&stat, &fstat(&directory)?) {
            return Err(Errno::STALE.into());
        }
        Frame::begin(parent, name, directory, spelling)
    } else {
        unlinkat(parent, name, AtFlags::empty())
            .map_err(|e| removal_error(e, "unlink", spelling))?;
        Ok(None)
    }
}
