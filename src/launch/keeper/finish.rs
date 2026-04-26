//! ADR 3.3 "Ending" and the clean-up of 3.5: nothing counts as ended before the kernel says so.
use super::chain::Sandbox;
use super::poll_until;
use crate::launch::io::{discard, end_input};
use crate::launch::protocol::{FromSupervisor, MAX_HOSTILE, ToSupervisor, receive, send};
use crate::launch::sound::Sound;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::net::{Shutdown, shutdown};
use rustix::process::{Signal, pidfd_send_signal};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

const KILLED: Duration = Duration::from_secs(5);
/// Against a flood.
const LAST: usize = 4096;

/// The other end of a pseudo-terminal whose client is gone: its programs see the end of the input
/// and can go on writing.
pub(super) struct Abandoned {
    terminal: OwnedFd,
    missing: usize,
    ended: bool,
}

impl Abandoned {
    pub fn new(terminal: OwnedFd) -> Abandoned {
        let mut new = Abandoned {
            terminal,
            missing: 2,
            ended: false,
        };
        // At once: a stopped output may never make the terminal ready.
        new.step();
        new
    }

    pub fn watch(&self) -> PollFd<'_> {
        let mut wanted = PollFlags::IN;
        wanted.set(PollFlags::OUT, !self.ended);
        PollFd::new(&self.terminal, wanted)
    }

    /// False: nobody can write to it any more.
    pub fn step(&mut self) -> bool {
        self.ended = self.ended || end_input(self.terminal.as_fd(), &mut self.missing);
        discard(self.terminal.as_fd())
    }
}

/// Ends the sandbox and reaps `bwrap`. Err: what is left; it may then be called again.
/// Never after an Ok: `bwrap` is reaped and its number could belong to another process.
pub(super) fn end(
    sandbox: &mut Sandbox,
    grace_ms: u32,
    stop: &[String],
    abandoned: &mut Vec<Abandoned>,
) -> std::result::Result<(), String> {
    // Before `first` no program can run, and the peer may still be the stage.
    if let (Some(control), Some(_)) = (&sandbox.control, &sandbox.first) {
        let message = ToSupervisor::Stop {
            grace_ms,
            argv: stop.to_vec(),
        };
        if send(control.as_fd(), &message, &[]).is_ok() {
            let grace = Duration::from_millis(grace_ms.into()) + Duration::from_secs(1);
            settled(sandbox, abandoned, grace);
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
    for (_, pidfd) in processes(sandbox) {
        // Whatever goes wrong here shows below as a process that is still there.
        let _ = pidfd_send_signal(pidfd, Signal::KILL);
    }
    let ended = settled(sandbox, abandoned, KILLED);
    // With either result, so that `left` tells when a box of it ends later.
    let quiet = sandbox.sound.as_ref().is_none_or(Sound::end);
    if quiet {
        sandbox.sound = None;
    }
    if !ended {
        let all = processes(sandbox);
        let left = all.iter().find(|(_, pidfd)| runs(pidfd));
        return Err(left.unwrap_or(&all[0]).0.clone());
    }
    if !quiet {
        return Err("the sound server".into());
    }
    // It has ended; this fails only where SIGCHLD is ignored and nothing is left to reap.
    let _ = sandbox.bwrap.wait();
    Ok(())
}

/// Pid 1, `bwrap` and `pasta`, as far as they are known, with their names; never empty.
fn processes(sandbox: &Sandbox) -> Vec<(String, &OwnedFd)> {
    let named = |pid: i32| format!("process {pid}");
    let mut all = vec![];
    all.extend((sandbox.first.iter()).map(|first| (named(first.pid), &first.pidfd)));
    all.extend((sandbox.stage.iter()).map(|(pid, pidfd)| (named(pid.as_raw_pid()), pidfd)));
    let child = named(sandbox.bwrap.id() as i32);
    let child = match sandbox.network {
        Some(_) => format!("pasta ({child})"),
        None => child,
    };
    all.push((child, &sandbox.pidfd));
    all
}

pub(super) fn runs(pidfd: &OwnedFd) -> bool {
    poll_until(&mut [PollFd::new(pidfd, PollFlags::IN)], Instant::now()) != Ok(1)
}

/// Those that still run.
pub(super) fn left(sandbox: &Sandbox) -> Vec<&OwnedFd> {
    let all = processes(sandbox).into_iter().map(|(_, pidfd)| pidfd);
    let all = all.chain(sandbox.sound.iter().flat_map(Sound::pidfds));
    all.filter(|pidfd| runs(pidfd)).collect()
}

/// End of file on the channel, all processes ended; false after `limit`.
fn settled(sandbox: &mut Sandbox, abandoned: &mut Vec<Abandoned>, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    let mut processes: Vec<&OwnedFd> = vec![&sandbox.pidfd];
    processes.extend(sandbox.first.as_ref().map(|first| &first.pidfd));
    processes.extend(sandbox.stage.as_ref().map(|(_, pidfd)| pidfd));
    loop {
        let mut waiting = processes.clone();
        waiting.extend(&sandbox.control);
        if waiting.is_empty() {
            return true;
        }
        let mut fds: Vec<PollFd> = (waiting.iter())
            .map(|fd| PollFd::new(*fd, PollFlags::IN))
            .collect();
        // A program that writes while it closes would use up its grace.
        fds.extend(abandoned.iter().map(Abandoned::watch));
        // The clock too: a flood keeps the channel readable for ever.
        if Instant::now() >= until || !matches!(poll_until(&mut fds, until), Ok(1..)) {
            return false;
        }
        let ended: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        let mut ended = ended.into_iter();
        processes.retain(|_| ended.next() != Some(true));
        // Always read, or a full channel would hold up pid 1.
        if let Some(control) = &sandbox.control
            && ended.next() == Some(true)
        {
            match receive::<FromSupervisor>(control.as_fd(), MAX_HOSTILE) {
                Ok(Some((message, _))) => {
                    let of_job = !matches!(
                        message,
                        FromSupervisor::Notice { .. }
                            | FromSupervisor::Idle {}
                            | FromSupervisor::Ready { .. }
                    );
                    if of_job && sandbox.last.len() < LAST {
                        sandbox.last.push(message);
                    }
                }
                Ok(None) | Err(_) => sandbox.control = None,
            }
        }
        abandoned.retain_mut(|terminal| ended.next() != Some(true) || terminal.step());
    }
}
