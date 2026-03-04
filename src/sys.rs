//! The only file with unsafe code. Owner by round: ADR 3.15.
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};

/// Takes over an inherited descriptor and closes it for child programs.
pub fn take_fd(fd: i32) -> io::Result<OwnedFd> {
    if fd < 3 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: fcntl reads no memory of ours; it fails on a closed descriptor.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor is open, and `main` calls this once, before anything else opens one.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
