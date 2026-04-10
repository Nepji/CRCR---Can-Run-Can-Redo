//! ADR 3.3 "Ending" and the clean-up of 3.5: nothing counts as ended before the kernel says so.
use super::chain::Sandbox;
use super::poll_until;
use crate::launch::protocol::{ToSupervisor, send};
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;
use rustix::net::{RecvFlags, Shutdown, recv, shutdown};
use rustix::process::{Signal, pidfd_send_signal};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

const KILLED: Duration = Duration::from_secs(5);

/// Ends the sandbox and reaps `bwrap`. Err: what is left; it may then be called again.
/// Never after an Ok: `bwrap` is reaped and its number could belong to another process.
pub(super) fn end(
    sandbox: &mut Sandbox,
    grace_ms: u32,
    stop: &[String],
) -> std::result::Result<(), String> {
    // Before `first` no program can run, and the peer may still be the stage.
    if let (Some(control), Some(_)) = (&sandbox.control, &sandbox.first) {
        let message = ToSupervisor::Stop {
            grace_ms,
            argv: stop.to_vec(),
        };
        if send(control.as_fd(), &message, &[]).is_ok() {
            let grace = Duration::from_millis(grace_ms.into()) + Duration::from_secs(1);
            settled(sandbox, grace);
        }
    }
    if sandbox.first.is_none() {
        // During set-up the child of `bwrap` does not die with it: it is in its group, or in a session
        // of its own and waits for `check`. What fails here shows in `settled`.
        let _ = sys::signal_group(sandbox.bwrap.id(), libc::SIGKILL);
        if let Some(control) = &sandbox.control {
            let _ = shutdown(control, Shutdown::Write);
        }
    }
    let first = sandbox.first.as_ref().map(|first| &first.pidfd);
    for pidfd in [Some(&sandbox.pidfd), first].into_iter().flatten() {
        // Whatever goes wrong here shows below as a process that is still there.
        let _ = pidfd_send_signal(pidfd, Signal::KILL);
    }
    if !settled(sandbox, KILLED) {
        let left = sandbox.first.as_ref().map(|first| first.pid);
        return Err(format!(
            "process {}",
            left.unwrap_or(sandbox.bwrap.id() as i32)
        ));
    }
    sandbox.bwrap.wait().map(drop).map_err(|e| e.to_string())
}

/// End of file on the channel, `bwrap` and pid 1 ended; false after `limit`.
fn settled(sandbox: &mut Sandbox, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    let mut processes: Vec<&OwnedFd> = vec![&sandbox.pidfd];
    processes.extend(sandbox.first.as_ref().map(|first| &first.pidfd));
    loop {
        // Read and dropped, or a full channel would hold up pid 1.
        if let Some(control) = &sandbox.control {
            match recv(control, &mut [0u8; 1], RecvFlags::DONTWAIT) {
                Ok((1.., _)) | Err(Errno::AGAIN | Errno::INTR) => {}
                Ok(_) | Err(_) => sandbox.control = None,
            }
        }
        let mut waiting = processes.clone();
        waiting.extend(&sandbox.control);
        if waiting.is_empty() {
            return true;
        }
        let mut fds: Vec<PollFd> = (waiting.iter())
            .map(|fd| PollFd::new(*fd, PollFlags::IN))
            .collect();
        // The clock too: a flood keeps the channel readable for ever.
        if Instant::now() >= until || !matches!(poll_until(&mut fds, until), Ok(1..)) {
            return false;
        }
        let ended: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        let mut ended = ended.into_iter();
        processes.retain(|_| ended.next() != Some(true));
    }
}
