//! Stage, `setup`, `check`, `ready` (ADR 3.8), each wait with a limit.
use super::processes::{self, First};
use super::{Cancel, compare, poll_until};
use crate::error::{Error, Kind, Result};
use crate::launch::args::Bwrap;
use crate::launch::protocol::{
    FromStage, FromSupervisor, MAX_MESSAGE, StagePart, ToStage, ToSupervisor, Tools, receive, send,
};
use crate::launch::sound::Sound;
use crate::launch::{stage, tools};
use crate::names::show;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{OFlags, fcntl_setfl};
use rustix::io::Errno;
use rustix::net::sockopt::socket_peercred;
use rustix::net::{AddressFamily, SocketFlags, SocketType, connect, socket_with};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use serde::Deserialize;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};

const STDERR: usize = 4096;

/// The stage, which becomes `bwrap`, and what belongs to it.
pub(super) struct Sandbox {
    pub bwrap: Child,
    pub pidfd: OwnedFd,
    errors: ChildStderr,
    pub control: Option<OwnedFd>,
    pub first: Option<First>,
    pub sound: Option<Sound>,
    /// What came about programs while it ended.
    pub last: Vec<FromSupervisor>,
}

pub(super) struct Limits {
    pub stage: Duration,
    pub ready: Duration,
}

/// A failed `exec` answers where the supervisor's `ready` is expected.
#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Stage(FromStage),
    Inside(FromSupervisor),
}

pub(super) fn build_failed(part: &str) -> Error {
    Error::new(Kind::Failed, "build_failed", vec![("part", part.into())])
}

pub(super) fn no_system(reason: String) -> Error {
    Error::new(Kind::System, "no_system", vec![("reason", reason)])
}

impl Sandbox {
    pub fn spawn(dir: &Path, own: &Path) -> Result<Sandbox> {
        let sh = tools::find("sh").ok_or_else(|| no_system("sh not found".into()))?;
        let failed = |cause: std::io::Error| build_failed("stage").because(cause);
        let mut command = Command::new(sh);
        command
            .args(["-c", r#"exec "$0" "$@""#])
            .arg(own)
            .arg("__stage")
            .arg(dir)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut bwrap = sys::spawn(&mut command, &[]).map_err(failed)?;
        let opened = pidfd_open(Pid::from_child(&bwrap), PidfdFlags::empty()).and_then(|pidfd| {
            let errors = bwrap.stderr.take().ok_or(Errno::BADF)?;
            fcntl_setfl(&errors, OFlags::NONBLOCK)?;
            Ok((pidfd, errors))
        });
        match opened {
            Ok((pidfd, errors)) => Ok(Sandbox {
                bwrap,
                pidfd,
                errors,
                control: None,
                first: None,
                sound: None,
                last: vec![],
            }),
            Err(error) => {
                // Best effort: the first error is the one to report.
                let _ = bwrap.kill();
                let _ = bwrap.wait();
                Err(failed(error.into()))
            }
        }
    }

    /// Up to a compared `ready` and the record of pid 1. After an error the caller calls `finish::end`.
    pub fn ready(
        &mut self,
        dir: BorrowedFd<'_>,
        tools: &Tools,
        bwrap: Bwrap,
        cancel: &Cancel<'_>,
        limits: &Limits,
    ) -> Result<()> {
        let until = Instant::now() + limits.stage;
        let control = self.connect(dir, cancel, until)?;
        let control = self.control.insert(control).try_clone();
        let control = control.map_err(|error| build_failed("stage").because(error))?;
        let setup = ToStage::Setup {
            nft: None,
            tools: tools.clone(),
            args: bwrap.args,
        };
        let files: Vec<BorrowedFd> = bwrap.files.iter().map(AsFd::as_fd).collect();
        send(control.as_fd(), &setup, &files).map_err(|error| self.reason(error))?;
        drop(bwrap.files);
        match self.answer(control.as_fd(), cancel, until, "stage")? {
            Answer::Stage(FromStage::StageReady {}) => {}
            Answer::Stage(answer) => return Err(stage_failed(answer)),
            Answer::Inside(_) => return Err(build_failed("stage")),
        }
        let until = Instant::now() + limits.ready;
        let check = ToSupervisor::Check {
            pins: bwrap.pins.clone(),
            masks: bwrap.masks.clone(),
        };
        send(control.as_fd(), &check, &[]).map_err(|error| self.reason(error))?;
        let checks = match self.answer(control.as_fd(), cancel, until, "self-check")? {
            Answer::Inside(FromSupervisor::Ready { checks }) => checks,
            Answer::Stage(answer) => return Err(stage_failed(answer)),
            Answer::Inside(_) => return Err(build_failed("self-check")),
        };
        compare::check(&checks, &bwrap.pins, &bwrap.identities, &bwrap.masks)
            .map_err(build_failed)?;
        let first = processes::first(Pid::from_child(&self.bwrap))?;
        processes::record(dir, self.first.insert(first))
    }

    /// The stage binds its socket at any time; the peer must be the process that was started.
    fn connect(
        &mut self,
        dir: BorrowedFd<'_>,
        cancel: &Cancel<'_>,
        until: Instant,
    ) -> Result<OwnedFd> {
        let failed = |error: Errno| build_failed("stage").because(error);
        let at = stage::address(dir, stage::SOCKET).map_err(failed)?;
        let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
        loop {
            let socket = socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, flags, None)
                .map_err(failed)?;
            match connect(&socket, &at) {
                Ok(()) => {
                    let peer = socket_peercred(&socket).map_err(failed)?;
                    if peer.pid != Pid::from_child(&self.bwrap) {
                        return Err(failed(Errno::PERM));
                    }
                    return Ok(socket);
                }
                Err(Errno::NOENT | Errno::CONNREFUSED) => {}
                Err(Errno::AGAIN) => return Err(Error::new(Kind::Refused, "busy", vec![])),
                Err(error) => return Err(failed(error)),
            }
            let now = Instant::now();
            if now >= until {
                return Err(build_failed("stage").because(Errno::TIMEDOUT));
            }
            if cancel.wait(
                self.pidfd.as_fd(),
                until.min(now + Duration::from_millis(10)),
            )? {
                return Err(self.ended());
            }
        }
    }

    fn answer(
        &mut self,
        control: BorrowedFd<'_>,
        cancel: &Cancel<'_>,
        until: Instant,
        part: &str,
    ) -> Result<Answer> {
        if !cancel.wait(control, until)? {
            return Err(build_failed(part).because(Errno::TIMEDOUT));
        }
        match receive::<Answer>(control, MAX_MESSAGE) {
            Ok(Some((answer, files))) if files.is_empty() => Ok(answer),
            Ok(Some(_)) => Err(build_failed(part)),
            Ok(None) => Err(self.ended()),
            Err(error) => Err(self.reason(error)),
        }
    }

    /// A broken channel says less than what `bwrap` printed.
    fn reason(&mut self, error: Error) -> Error {
        // Its files are closed some moments before it counts as ended.
        let mut fds = [PollFd::new(&self.pidfd, PollFlags::IN)];
        match poll_until(&mut fds, Instant::now() + Duration::from_millis(200)) {
            Ok(1..) => self.ended(),
            _ => error,
        }
    }

    fn ended(&mut self) -> Error {
        let mut text = [0; STDERR];
        let length = rustix::io::read(&self.errors, &mut text).unwrap_or(0);
        ended_with(&text[..length])
    }
}

/// The text only chooses between two refusals.
fn ended_with(stderr: &[u8]) -> Error {
    let text = String::from_utf8_lossy(stderr);
    let first = show(text.lines().next().unwrap_or_default().as_bytes());
    let text = text.to_ascii_lowercase();
    if text.contains("namespace") || text.contains("uid map") {
        return no_system(first);
    }
    let error = build_failed("bubblewrap");
    if first.is_empty() {
        return error;
    }
    error.because(show(stderr))
}

fn stage_failed(answer: FromStage) -> Error {
    match answer {
        FromStage::StageFailed { part, stderr, .. } => {
            let part = match part {
                StagePart::Nft => "nft",
                StagePart::Exec => "bubblewrap",
            };
            build_failed(part).because(show(stderr.as_bytes()))
        }
        FromStage::StageReady {} => build_failed("stage"),
    }
}

#[cfg(test)]
pub(super) mod tests;
