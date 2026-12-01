//! Unix-domain socket framing for interpose-based write observation (macOS)
//! and cross-platform unit testing.

use std::ffi::OsStr;
use std::io::Read;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Mutex;

use crate::persist::ObservationState;

/// Parse and handle a single framed message (`W<path>\0` or `S<sip_path>\0`).
pub(crate) fn handle_framed_message(
    buf: &[u8],
    state: &Mutex<ObservationState>,
    is_vcs_diagnostic: bool,
) {
    let Some((&kind, rest)) = buf.split_first() else {
        return;
    };
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let payload = &rest[..end];
    if payload.is_empty() {
        return;
    }
    let mut guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match kind {
        b'W' => guard.record_pre_write_with_provenance(
            Path::new(OsStr::from_bytes(payload)),
            is_vcs_diagnostic,
        ),
        b'S' => guard.record_partial_reason(format!(
            "executed SIP-protected binary: {}",
            String::from_utf8_lossy(payload)
        )),
        _ => {}
    }
}

/// Read one NUL-terminated message from `stream`, handle it, and send 1-byte ACK.
pub(crate) fn serve_unix_message(mut stream: UnixStream, handle: impl FnOnce(&UnixStream, &[u8])) {
    let mut buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while buf.len() < 8192 {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                buf.push(byte[0]);
                if byte[0] == 0 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    handle(&stream, &buf);
    let _ = stream.write_all(&[1u8]);
}
