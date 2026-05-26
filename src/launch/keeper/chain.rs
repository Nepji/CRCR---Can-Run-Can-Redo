//! Stage, `setup`, `check`, `ready` (ADR 3.8), each wait with a limit.
use super::finish::runs;
use super::processes::{self, First};
use super::{Cancel, compare, poll_until};
use crate::error::{Error, Kind, Result};
use crate::launch::args::Bwrap;
use crate::launch::network::{self, Network};
use crate::launch::protocol::{
    FromStage, FromSupervisor, MAX_MESSAGE, StagePart, ToStage, ToSupervisor, Tools, receive, send,
};
use crate::launch::sound::Sound;
use crate::launch::{stage, tools};
use crate::names::show;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;
use rustix::net::sockopt::socket_peercred;
use rustix::net::{AddressFamily, SocketFlags, SocketType, connect, socket_with};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use serde::Deserialize;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const STDERR: usize = 4096;
const ENDED: &str = "the stage has ended";

/// The stage, which becomes `bwrap`, and what belongs to it.
pub(super) struct Sandbox {
    /// The keeper's child. With a network it is `pasta`, and its child `stage` becomes `bwrap`.
    pub bwrap: Child,
    pub pidfd: OwnedFd,
    pub stage: Option<(Pid, OwnedFd)>,
    pub network: Option<Network>,
    errors: OwnedFd,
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

pub(super) fn no_system(mut reason: String) -> Error {
    // The text puts its own full stop behind it.
    reason.truncate(reason.trim_end_matches(['.', ' ']).len());
    Error::new(Kind::System, "no_system", vec![("reason", reason)])
}

impl Sandbox {
    pub fn spawn(dir: &Path, own: &Path, network: Option<Network>) -> Result<Sandbox> {
        let sh = tools::find("sh").ok_or_else(|| no_system("sh not found".into()))?;
        let refused = match &network {
            Some(network) => network::failed(&network.folder, "pasta does not start"),
            None => build_failed("stage"),
        };
        let mut command = match &network {
            Some(network) => {
                let mut command = Command::new(&network.program);
                command.args(&network.pasta).arg("--").arg(sh);
                command
            }
            None => Command::new(sh),
        };
        command
            .args(["-c", r#"exec "$0" "$@""#])
            .arg(own)
            .arg("__stage")
            .arg(dir)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        let errors = match errors_of(&mut command) {
            Ok(errors) => errors,
            Err(cause) => return Err(refused.because(cause)),
        };
        let mut bwrap = match sys::spawn(&mut command, &[]) {
            Ok(child) => child,
            Err(cause) => return Err(refused.because(cause)),
        };
        match pidfd_open(Pid::from_child(&bwrap), PidfdFlags::empty()) {
            Ok(pidfd) => Ok(Sandbox {
                bwrap,
                pidfd,
                stage: None,
                network,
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
                Err(refused.because(error))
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
            nft: self.network.as_ref().map(|network| network.rules.clone()),
            tools: tools.clone(),
            args: bwrap.args,
        };
        let files: Vec<BorrowedFd> = bwrap.files.iter().map(AsFd::as_fd).collect();
        send(control.as_fd(), &setup, &files).map_err(|error| self.reason(error))?;
        drop(bwrap.files);
        match self.answer(control.as_fd(), cancel, until, "stage")? {
            Answer::Stage(FromStage::StageReady {}) => {}
            Answer::Stage(answer) => return Err(self.stage_failed(answer)),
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
            Answer::Stage(answer) => return Err(self.stage_failed(answer)),
            Answer::Inside(_) => return Err(build_failed("self-check")),
        };
        let (pins, identities, masks) = (&bwrap.pins, &bwrap.identities, &bwrap.masks);
        let network = self.network.as_ref();
        compare::check(&checks, pins, identities, masks, network.is_some()).map_err(|part| {
            match network {
                Some(network) if part == compare::RULES => {
                    let reason = "the network rules are not in force";
                    let errnos = format!("{:?}", checks.closed_errnos);
                    network::failed(&network.folder, reason).because(errnos)
                }
                _ => build_failed(part),
            }
        })?;
        let first = match &self.stage {
            Some((stage, pidfd)) => {
                let first = processes::first(*stage)?;
                // Only while it lives, its number is its own.
                if !runs(pidfd) {
                    return Err(build_failed("process 1").because(ENDED));
                }
                first
            }
            None => processes::first(Pid::from_child(&self.bwrap))?,
        };
        processes::record(dir, self.first.insert(first))
    }

    /// Until the stage is ready, a failure with a network is one of the network.
    fn no_stage(&self, cause: Errno) -> Error {
        match &self.network {
            Some(network) => network::failed(&network.folder, "pasta did not start the sandbox"),
            None => build_failed("stage"),
        }
        .because(cause)
    }

    /// The stage binds its socket at any time; the peer must be the process that was started, or
    /// the child of `pasta`.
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
                    let child = Pid::from_child(&self.bwrap);
                    if let Some(network) = &self.network {
                        let stage = apart(peer.pid, child).map_err(|cause| {
                            let reason = "pasta made no network of its own";
                            network::failed(&network.folder, reason).because(cause)
                        })?;
                        self.stage = Some((peer.pid, stage));
                    } else if peer.pid != child {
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
                return Err(self.no_stage(Errno::TIMEDOUT));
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
            return Err(match part {
                "stage" => self.no_stage(Errno::TIMEDOUT),
                _ => build_failed(part).because(Errno::TIMEDOUT),
            });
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
        let stage = self.stage.as_ref().map_or(&self.pidfd, |(_, pidfd)| pidfd);
        let mut fds = [PollFd::new(stage, PollFlags::IN)];
        match poll_until(&mut fds, Instant::now() + Duration::from_millis(200)) {
            Ok(1..) => self.ended(),
            _ => error,
        }
    }

    fn ended(&mut self) -> Error {
        let mut text = [0; STDERR];
        let length = rustix::io::read(&self.errors, &mut text).unwrap_or(0);
        let text = &text[..length];
        let error = ended_with(text);
        let Some(network) = self.network.as_ref().filter(|_| self.stage.is_none()) else {
            return error;
        };
        // `pasta`, the shell or the stage has ended, and `pasta` ends with its child.
        let all = String::from_utf8_lossy(text);
        let mut lines = all.lines();
        let error = match lines.next() {
            _ if error.code != "build_failed" => error,
            Some(line) => network::failed(&network.folder, show(line.as_bytes())),
            None => network::failed(&network.folder, "pasta ended"),
        };
        match lines.next() {
            // The first line can be only a warning.
            Some(_) => error.because(show(text)),
            None => error,
        }
    }

    fn stage_failed(&self, answer: FromStage) -> Error {
        let FromStage::StageFailed { part, stderr, .. } = answer else {
            return build_failed("stage");
        };
        match (part, &self.network) {
            (StagePart::Nft, Some(network)) => {
                network::failed(&network.folder, "nft did not load the network rules")
            }
            (StagePart::Nft, None) => build_failed("nft"),
            (StagePart::Exec, _) => build_failed("bubblewrap"),
        }
        .because(show(stderr.as_bytes()))
    }
}

/// The pidfd of a child of `pasta` that has left the network of this process.
fn apart(stage: Pid, pasta: Pid) -> std::result::Result<OwnedFd, String> {
    let stage = stage.as_raw_pid();
    let (pidfd, _) = processes::child_of(stage, pasta)?;
    let network = |process: &str| {
        let path = format!("/proc/{process}/ns/net");
        let file = std::fs::metadata(&path).map_err(|error| format!("{path}: {error}"))?;
        Ok::<_, String>((file.dev(), file.ino()))
    };
    if network(&stage.to_string())? == network("self")? {
        return Err("it has the network of the host".into());
    }
    if !runs(&pidfd) {
        return Err(ENDED.into());
    }
    Ok(pidfd)
}

/// Both ends do not block: after the start nobody reads, and a full pipe must not stop `pasta`.
fn errors_of(command: &mut Command) -> rustix::io::Result<OwnedFd> {
    let (errors, theirs) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
    command.stderr(theirs);
    Ok(errors)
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

#[cfg(test)]
pub(super) mod tests;
