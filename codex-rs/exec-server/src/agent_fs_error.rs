//! Capture the syscall and the user's operand spelling where the operation
//! fails. Permission policy and identity checks are not Node syscalls.

use codex_file_system::AgentFsError;
use std::io;

/// Build the same JS error for a syscall failure established by an overlay.
/// The caller must know the syscall, operands and executor errno.
pub fn agent_fs_syscall_error(
    errno: i32,
    syscall: &'static str,
    path: Option<&str>,
    dest: Option<&str>,
) -> AgentFsError {
    Failure::at(io::Error::from_raw_os_error(errno), syscall, path, dest).into_error()
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) source: io::Error,
    call: Option<Call>,
}

#[derive(Debug)]
struct Call {
    syscall: &'static str,
    path: Option<String>,
    dest: Option<String>,
}

impl From<io::Error> for Failure {
    fn from(source: io::Error) -> Self {
        Self { source, call: None }
    }
}

#[cfg(unix)]
impl From<rustix::io::Errno> for Failure {
    fn from(errno: rustix::io::Errno) -> Self {
        Self::from(io::Error::from(errno))
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.source.fmt(f)
    }
}
impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

impl Failure {
    pub(crate) fn at(
        error: impl Into<io::Error>,
        syscall: &'static str,
        path: Option<&str>,
        dest: Option<&str>,
    ) -> Self {
        Self {
            source: error.into(),
            call: Some(Call {
                syscall,
                path: path.map(str::to_owned),
                dest: dest.map(str::to_owned),
            }),
        }
    }

    pub(crate) fn is_syscall(&self) -> bool {
        self.call.is_some()
    }

    pub(crate) fn into_error(self) -> AgentFsError {
        let raw = self.source.raw_os_error();
        let system = system_error(&self.source);
        let Some(call) = self.call else {
            let code =
                system
                    .map(|(_, code, _)| code)
                    .unwrap_or_else(|| match self.source.kind() {
                        io::ErrorKind::PermissionDenied => "EACCES",
                        io::ErrorKind::Unsupported => "ENOTSUP",
                        io::ErrorKind::NotFound => "ENOENT",
                        io::ErrorKind::InvalidInput => "EINVAL",
                        // Identity changes reject review, not a Node syscall.
                        io::ErrorKind::StaleNetworkFileHandle => "ESTALE",
                        _ => "EIO",
                    });
            return AgentFsError {
                code: code.into(),
                message: self.source.to_string(),
                errno: None,
                syscall: None,
                path: None,
                dest: None,
            };
        };
        let unknown_errno = raw.map(|n| -n).unwrap_or(-1);
        let unknown = format!("Unknown system error {unknown_errno}");
        let (errno, code, description) = system.unwrap_or((unknown_errno, &unknown, &unknown));
        let mut message = format!("{code}: {description}, {}", call.syscall);
        if let Some(path) = &call.path {
            message.push_str(&format!(" '{path}'"));
        }
        if let Some(dest) = &call.dest {
            message.push_str(&format!(" -> '{dest}'"));
        }
        if call.syscall == "rename" && code == "EXDEV" {
            message.push_str(" (use fs.copyFile + fs.rm across mounts)");
        }
        let directory = call.syscall == "rm" && self.source.kind() == io::ErrorKind::IsADirectory;
        AgentFsError {
            code: if directory { "ERR_FS_EISDIR" } else { code }.to_owned(),
            message: if directory {
                format!(
                    "Path is a directory: rm returned EISDIR (is a directory) {}",
                    call.path.as_deref().unwrap_or_default()
                )
            } else {
                message
            },
            errno: Some(if directory { -errno } else { errno }),
            syscall: Some(call.syscall.into()),
            path: call.path,
            dest: call.dest,
        }
    }
}

// libuv's stable descriptions, not localized libc strerror output.
#[cfg(unix)]
fn system_error(error: &io::Error) -> Option<(i32, &'static str, &'static str)> {
    let errno = error.raw_os_error()?;
    macro_rules! names {
        ($($(#[$meta:meta])* $code:ident => $message:literal),* $(,)?) => {
            match errno { $($(#[$meta])* libc::$code => Some((-errno, stringify!($code), $message)),)* _ => None }
        };
    }
    names! {
        E2BIG => "argument list too long",
        EACCES => "permission denied",
        EADDRINUSE => "address already in use",
        EADDRNOTAVAIL => "address not available",
        EAFNOSUPPORT => "address family not supported",
        EAGAIN => "resource temporarily unavailable",
        EALREADY => "connection already in progress",
        EBADF => "bad file descriptor",
        EBUSY => "resource busy or locked",
        ECANCELED => "operation canceled",
        ECONNABORTED => "software caused connection abort",
        ECONNREFUSED => "connection refused",
        ECONNRESET => "connection reset by peer",
        EDESTADDRREQ => "destination address required",
        EEXIST => "file already exists",
        EFAULT => "bad address in system call argument",
        EFBIG => "file too large",
        #[cfg(target_vendor = "apple")]
        EFTYPE => "inappropriate file type or format",
        EHOSTDOWN => "host is down",
        EHOSTUNREACH => "host is unreachable",
        EILSEQ => "illegal byte sequence",
        EINTR => "interrupted system call",
        EINVAL => "invalid argument",
        EIO => "i/o error",
        EISCONN => "socket is already connected",
        EISDIR => "illegal operation on a directory",
        ELOOP => "too many symbolic links encountered",
        EMFILE => "too many open files",
        EMLINK => "too many links",
        EMSGSIZE => "message too long",
        ENAMETOOLONG => "name too long",
        ENETDOWN => "network is down",
        ENETUNREACH => "network is unreachable",
        ENFILE => "file table overflow",
        ENOBUFS => "no buffer space available",
        ENODATA => "no data available",
        ENODEV => "no such device",
        ENOENT => "no such file or directory",
        ENOEXEC => "exec format error",
        ENOMEM => "not enough memory",
        #[cfg(target_os = "linux")]
        ENONET => "machine is not on the network",
        ENOPROTOOPT => "protocol not available",
        ENOSPC => "no space left on device",
        ENOSYS => "function not implemented",
        ENOTCONN => "socket is not connected",
        ENOTDIR => "not a directory",
        ENOTEMPTY => "directory not empty",
        ENOTSOCK => "socket operation on non-socket",
        ENOTSUP => "operation not supported on socket",
        ENOTTY => "inappropriate ioctl for device",
        ENXIO => "no such device or address",
        EOVERFLOW => "value too large for defined data type",
        EPERM => "operation not permitted",
        EPIPE => "broken pipe",
        EPROTO => "protocol error",
        EPROTONOSUPPORT => "protocol not supported",
        EPROTOTYPE => "protocol wrong type for socket",
        ERANGE => "result too large",
        #[cfg(target_os = "linux")]
        EREMOTEIO => "remote I/O error",
        EROFS => "read-only file system",
        ESHUTDOWN => "cannot send after transport endpoint shutdown",
        ESOCKTNOSUPPORT => "socket type not supported",
        ESPIPE => "invalid seek",
        ESRCH => "no such process",
        ETIMEDOUT => "connection timed out",
        ETXTBSY => "text file is busy",
        #[cfg(target_os = "linux")]
        EUNATCH => "protocol driver not attached",
        EXDEV => "cross-device link not permitted",
    }
}

#[cfg(not(unix))]
fn system_error(error: &io::Error) -> Option<(i32, &'static str, &'static str)> {
    use io::ErrorKind as Kind;
    Some(match error.kind() {
        Kind::PermissionDenied => (-4092, "EACCES", "permission denied"),
        Kind::NotFound => (-4058, "ENOENT", "no such file or directory"),
        Kind::AlreadyExists => (-4075, "EEXIST", "file already exists"),
        Kind::IsADirectory => (-4068, "EISDIR", "illegal operation on a directory"),
        Kind::NotADirectory => (-4052, "ENOTDIR", "not a directory"),
        Kind::DirectoryNotEmpty => (-4051, "ENOTEMPTY", "directory not empty"),
        Kind::InvalidInput => (-4071, "EINVAL", "invalid argument"),
        Kind::Unsupported => (-4049, "ENOTSUP", "operation not supported on socket"),
        _ => return None,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::agent_fs_syscall_error;

    #[test]
    fn exdev_rename_includes_cross_mount_hint() {
        let err = agent_fs_syscall_error(libc::EXDEV, "rename", Some("a"), Some("/tmp/a"));
        assert_eq!(err.code, "EXDEV");
        assert_eq!(err.syscall.as_deref(), Some("rename"));
        assert_eq!(
            err.message,
            "EXDEV: cross-device link not permitted, rename 'a' -> '/tmp/a' (use fs.copyFile + fs.rm across mounts)"
        );

        let non_rename = agent_fs_syscall_error(libc::EXDEV, "link", Some("a"), Some("/tmp/a"));
        assert_eq!(
            non_rename.message,
            "EXDEV: cross-device link not permitted, link 'a' -> '/tmp/a'"
        );
    }
}
