//! The daemon's log: timestamped lines on stderr, which `ruche daemon` points
//! at `daemon.log`.

use std::fmt::Display;
use std::fs::OpenOptions;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

/// Past this size the log is started over when the daemon starts.
const MAX_LOG_SIZE: u64 = 1024 * 1024;

/// Sends stdout and stderr to `path` (appending), so that panics land in the
/// log too.
pub fn redirect_stdio(path: &Path) -> io::Result<()> {
    let too_big = std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > MAX_LOG_SIZE);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .truncate(false)
        .open(path)?;
    if too_big {
        file.set_len(0)?;
    }
    for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both descriptors are valid for the whole call.
        if unsafe { libc::dup2(file.as_raw_fd(), fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn log(message: impl Display) {
    eprintln!("{} [{}] {message}", timestamp(), std::process::id());
}

/// Local time as `2026-11-28 09:46:03`.
fn timestamp() -> String {
    let mut buffer = [0u8; 32];
    // SAFETY: `tm` is filled by `localtime_r` before `strftime` reads it, and
    // `strftime` writes at most `buffer.len()` bytes.
    let len = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%Y-%m-%d %H:%M:%S".as_ptr(),
            &tm,
        )
    };
    String::from_utf8_lossy(&buffer[..len]).into_owned()
}
