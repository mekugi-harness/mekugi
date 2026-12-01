//! Provenance of the process waiting for its pre-write acknowledgement.
use std::collections::HashMap;
use std::io;
use std::io::Read;
use std::io::Write;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Mutex;

use crate::git_argv::is_vcs_diagnostic_git_argv;
use crate::ipc::handle_framed_message;
use crate::persist::ObservationState;

const WRAPPER_HELLO: &[u8] = b"H\0";

pub(super) fn register_wrapper(path: &Path) -> io::Result<()> {
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(WRAPPER_HELLO)?;
    stream.read_exact(&mut [0])
}

struct CachedWriter {
    token: [u32; 8],
    diagnostic: bool,
}

#[derive(Default)]
pub(super) struct ProcessProvenance {
    wrapper: Option<u32>,
    // Darwin's audit token includes the pid and pidversion. Unlike a process
    // start time alone it distinguishes exec (e.g. a shell exec'ing git).
    writers: HashMap<(u32, u64, u64), CachedWriter>,
}

impl ProcessProvenance {
    pub(super) fn handle_message(
        &mut self,
        peer: &UnixStream,
        frame: &[u8],
        state: &Mutex<ObservationState>,
    ) {
        if frame == WRAPPER_HELLO {
            if self.wrapper.is_none() {
                self.wrapper = peer_words(peer, libc::LOCAL_PEERPID).map(|[pid]| pid);
            }
            return;
        }
        let diagnostic = frame.first() == Some(&b'W') && self.is_diagnostic(peer);
        handle_framed_message(frame, state, diagnostic);
    }

    fn is_diagnostic(&mut self, peer: &UnixStream) -> bool {
        let Some([pid]) = peer_words(peer, libc::LOCAL_PEERPID) else {
            return false;
        };
        let Some(info) = process_info(pid) else {
            return false;
        };
        let identity = (pid, info.pbi_start_tvsec, info.pbi_start_tvusec);
        let token = peer_words(peer, libc::LOCAL_PEERTOKEN);
        if let Some(token) = token
            && let Some(cached) = self.writers.get(&identity)
            && token == cached.token
        {
            return cached.diagnostic;
        }
        let diagnostic = classify_writer(info, self.wrapper);
        if let Some(token) = token {
            self.writers
                .insert(identity, CachedWriter { token, diagnostic });
        }
        diagnostic
    }
}

fn peer_words<const N: usize>(peer: &UnixStream, option: i32) -> Option<[u32; N]> {
    let mut words = [0; N];
    let size = size_of_val(&words) as libc::socklen_t;
    let mut len = size;
    // SAFETY: words is writable for len bytes and peer owns the descriptor.
    let result = unsafe {
        libc::getsockopt(
            peer.as_raw_fd(),
            libc::SOL_LOCAL,
            option,
            words.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (result == 0 && len == size).then_some(words)
}

fn process_info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: info is aligned, writable for size bytes, and only read
    // after libproc reports that the whole structure was initialized.
    let copied = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    (copied == size).then(|| unsafe { info.assume_init() })
}

fn classify_writer(mut info: libc::proc_bsdinfo, wrapper: Option<u32>) -> bool {
    let writer = info.pbi_pid;
    let mut inherited = false;
    loop {
        let pid = info.pbi_pid;
        if info
            .pbi_comm
            .starts_with(&[b'g' as _, b'i' as _, b't' as _, 0])
            && diagnostic_git_process(pid, pid != writer)
        {
            if pid == writer {
                return true;
            }
            inherited = true;
        }
        if Some(pid) == wrapper {
            return inherited;
        }
        if wrapper.is_none() || info.pbi_ppid <= 1 {
            break;
        }
        let Some(parent) = process_info(info.pbi_ppid) else {
            break;
        };
        info = parent;
    }
    false
}

fn diagnostic_git_process(pid: u32, ancestor: bool) -> bool {
    // KERN_PROCARGS2 returns argc, the executable path, NUL padding, argv,
    // then environment entries. Never interpret environment bytes as argv.
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as i32];
    // SAFETY: sysconf takes only the argument-limit selector.
    let Ok(mut size) = usize::try_from(unsafe { libc::sysconf(libc::_SC_ARG_MAX) }) else {
        return false;
    };
    let mut buf = vec![0u8; size];
    // SAFETY: mib and buf describe valid buffers of their supplied lengths;
    // a null newp requests a read-only query.
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return false;
    }
    buf.truncate(size);
    let Some((argc, data)) = buf.split_first_chunk::<4>() else {
        return false;
    };
    let Ok(argc) = usize::try_from(i32::from_ne_bytes(*argc)) else {
        return false;
    };
    let Some(path_end) = data.iter().position(|&byte| byte == 0) else {
        return false;
    };
    let argv = &data[path_end..];
    let Some(start) = argv.iter().position(|&byte| byte != 0) else {
        return false;
    };
    is_vcs_diagnostic_git_argv(argv[start..].split(|&byte| byte == 0).take(argc), ancestor)
}
