//! Pid 1 of the sandbox (ADR 3.5): one thread, one poll loop. It starts, signals and reaps.
use crate::error::{Error, Kind, Result};
use crate::inside::{checks, renderer};
use crate::launch::protocol::{
    FromSupervisor, MAX_MESSAGE, MAX_PACKET, Notice, ToSupervisor, receive, send,
};
use crate::names::decode;
use crate::sys;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{SocketType, sockopt::socket_type};
use rustix::process::{DumpableBehavior, set_dumpable_behavior};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod processes;
mod xwayland_state;
#[cfg(test)]
use xwayland_state::{XAction, XWAYLAND_TIME};
use xwayland_state::{XEvent, XState, XStatus};

const FORCE_TIME: Duration = Duration::from_secs(1);
const GRACE_MAX_MS: u32 = 5000;

fn failed(part: &str, cause: impl ToString) -> Error {
    let args = vec![("part", part.to_string())];
    Error::new(Kind::Failed, "build_failed", args).because(cause)
}

/// The keeper broke the protocol.
fn wrong(cause: &str) -> Error {
    failed("control channel", cause)
}

fn name(text: &str) -> Result<OsString> {
    let bytes = decode(text).ok_or_else(|| wrong("a name in the wrong form"))?;
    Ok(OsString::from_vec(bytes))
}

fn names(texts: &[String]) -> Result<Vec<OsString>> {
    texts.iter().map(|text| name(text)).collect()
}

struct Stopping {
    until: Instant,
    /// The engine's forced stop.
    argv: Vec<OsString>,
    forced: bool,
}

struct Supervisor {
    control: OwnedFd,
    signals: OwnedFd,
    /// pid to (job, helper), for jobs that are not reaped yet.
    running: HashMap<u32, (u32, bool)>,
    used: HashSet<u32>,
    /// Process groups of jobs that may still have members.
    groups: HashSet<u32>,
    /// Pids, so also session numbers, of helpers.
    helpers: HashSet<u32>,
    idle: bool,
    /// Environment of the last `start`.
    env: Vec<(OsString, OsString)>,
    listened: bool,
    listener: Option<OwnedFd>,
    server_args: Vec<String>,
    /// Xwayland and its number descriptor.
    server: Option<(Child, OwnedFd)>,
    x: XStatus,
    renderer_at: Vec<Instant>,
    gpu_told: bool,
    stopping: Option<Stopping>,
}

impl Supervisor {
    fn send(&self, msg: FromSupervisor) -> Result<()> {
        send(self.control.as_fd(), &msg, &[])
    }

    fn notice(&self, notice: Notice, reason: &str) -> Result<()> {
        let reason = reason.chars().take(200).collect();
        self.send(FromSupervisor::Notice { notice, reason })
    }

    /// One message from the keeper; false at end of file.
    fn message(&mut self) -> Result<bool> {
        let Some((msg, files)) = receive::<ToSupervisor>(self.control.as_fd(), MAX_PACKET)? else {
            return Ok(false);
        };
        let expected = if matches!(msg, ToSupervisor::Start { .. }) {
            3
        } else {
            0
        };
        if files.len() != expected {
            return Err(wrong("wrong number of descriptors"));
        }
        match msg {
            ToSupervisor::Check { .. } => return Err(wrong("a second check")),
            ToSupervisor::Start {
                job,
                argv,
                env,
                cwd,
                helper,
                xwayland,
            } => {
                if !self.used.insert(job) {
                    return Err(wrong("a job number used before"));
                }
                let argv = names(&argv)?;
                let env = env
                    .iter()
                    .map(|(key, value)| Ok((name(key)?, name(value)?)))
                    .collect::<Result<Vec<_>>>()?;
                let cwd = name(&cwd)?;
                let Some((program, args)) = argv.split_first() else {
                    return Err(wrong("no program"));
                };
                if self.stopping.is_some() {
                    let errno = libc::ECANCELED;
                    self.send(FromSupervisor::StartFailed { job, errno })?;
                    return Ok(true);
                }
                if let Some(server_args) = xwayland {
                    self.server_args = server_args;
                    self.listen()?;
                }
                let Ok([input, output, errors]) = <[OwnedFd; 3]>::try_from(files) else {
                    return Err(wrong("wrong number of descriptors"));
                };
                let mut command = Command::new(program);
                command.args(args).env_clear().current_dir(cwd);
                command.envs(env.iter().map(|(key, value)| (key, value)));
                command.stdin(input).stdout(output).stderr(errors);
                let started = sys::spawn(&mut command, &[]);
                // Our copies of the three descriptors go with it.
                drop(command);
                self.env = env;
                match started {
                    Ok(child) => {
                        self.started(job, child.id(), helper);
                        self.send(FromSupervisor::Started { job })?;
                    }
                    Err(error) => {
                        let errno = error.raw_os_error().unwrap_or(libc::EIO);
                        self.send(FromSupervisor::StartFailed { job, errno })?;
                    }
                }
            }
            ToSupervisor::Signal { job, signal } => {
                if !(1..=64).contains(&signal) {
                    return Err(wrong("no such signal"));
                }
                // A job that has ended is not in the map: the two messages crossed.
                if let Some((&pid, _)) = self.running.iter().find(|(_, of)| of.0 == job) {
                    let _ = sys::signal_group(pid, signal);
                }
            }
            ToSupervisor::Stop { grace_ms, argv } => self.stop(grace_ms, names(&argv)?)?,
        }
        Ok(true)
    }

    fn started(&mut self, job: u32, pid: u32, helper: bool) {
        self.running.insert(pid, (job, helper));
        self.groups.insert(pid);
        if helper {
            self.helpers.insert(pid);
            return;
        }
        self.helpers.remove(&pid);
        self.idle = false;
        let now = Instant::now();
        if !self.gpu_told {
            self.renderer_at
                .extend([5, 15].map(|seconds| now + Duration::from_secs(seconds)));
        }
    }

    fn stop(&mut self, grace_ms: u32, argv: Vec<OsString>) -> Result<()> {
        let grace = Duration::from_millis(grace_ms.min(GRACE_MAX_MS).into());
        let until = Instant::now() + grace;
        self.busy()?;
        for &group in &self.groups {
            let _ = sys::signal_group(group, libc::SIGTERM);
        }
        match &mut self.stopping {
            Some(stopping) if !stopping.forced => stopping.until = stopping.until.min(until),
            Some(_) => {}
            None => {
                self.stopping = Some(Stopping {
                    until,
                    argv,
                    forced: false,
                });
            }
        }
        Ok(())
    }

    /// Runs the engine's forced stop; if it does not start, the time limit ends the sandbox anyway.
    fn force(&self, argv: &[OsString]) {
        let Some((program, args)) = argv.split_first() else {
            return;
        };
        let mut command = Command::new(program);
        command.args(args).env_clear();
        command.envs(self.env.iter().map(|(key, value)| (key, value)));
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let _ = sys::spawn(command.stderr(Stdio::null()), &[]);
    }

    fn timers(&mut self, now: Instant) -> Result<()> {
        self.xwayland(XEvent::Tick, "no display number within 5 s")?;
        let due = self.renderer_at.iter().any(|&at| at <= now);
        self.renderer_at.retain(|&at| at > now);
        if due && let Some(reason) = renderer::software() {
            self.gpu_told = true;
            self.renderer_at.clear();
            self.notice(Notice::GpuSoftware, &reason)?;
        }
        Ok(())
    }

    fn serve(mut self) -> Result<u8> {
        loop {
            let now = Instant::now();
            if self.stopping.is_some() {
                if !self.busy()? {
                    return Ok(0);
                }
                let due = self.stopping.take_if(|stopping| now >= stopping.until);
                if let Some(stopping) = due {
                    if stopping.forced || stopping.argv.is_empty() {
                        return Ok(0);
                    }
                    self.force(&stopping.argv);
                    self.stopping = Some(Stopping {
                        until: now + FORCE_TIME,
                        forced: true,
                        ..stopping
                    });
                }
            }
            self.timers(now)?;

            let starting = match self.x.state {
                XState::Starting(until) => Some(until),
                _ => None,
            };
            let next = starting
                .into_iter()
                .chain(self.renderer_at.iter().copied())
                .chain(self.stopping.as_ref().map(|stopping| stopping.until))
                .min();
            let timeout = next
                .map(|at| Timespec::try_from(at.saturating_duration_since(now)))
                .transpose()
                .map_err(|error| failed("self-check", error))?;
            // An entry that is not wanted now asks for nothing.
            let listener = self
                .listener
                .as_ref()
                .filter(|_| self.x.state == XState::Listening);
            let number = self.server.as_ref().filter(|_| starting.is_some());
            let mut fds = vec![
                PollFd::new(&self.control, PollFlags::IN),
                PollFd::new(&self.signals, PollFlags::IN),
            ];
            fds.extend(listener.map(|fd| PollFd::new(fd, PollFlags::IN)));
            fds.extend(number.map(|server| PollFd::new(&server.1, PollFlags::IN)));
            let (listening, numbering) = (listener.is_some(), number.is_some());
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(error) => return Err(failed("self-check", error)),
            }
            let mut ready = fds.iter().map(|fd| !fd.revents().is_empty());
            let control = ready.next() == Some(true);
            let ended = ready.next() == Some(true);
            let connected = listening && ready.next() == Some(true);
            let numbered = numbering && ready.next() == Some(true);
            drop(fds);

            if ended {
                self.reap()?;
            }
            if connected && self.x.state == XState::Listening {
                self.connect()?;
            }
            if numbered && matches!(self.x.state, XState::Starting(_)) {
                self.number()?;
            }
            if control && !self.message()? {
                return Ok(0);
            }
        }
    }
}

/// `crcr __inside FD`.
pub fn main(control: OwnedFd) -> Result<u8> {
    // Programs must not reach our descriptors through /proc/1/fd.
    set_dumpable_behavior(DumpableBehavior::NotDumpable)
        .map_err(|error| failed("self-check", error))?;
    if socket_type(&control) != Ok(SocketType::SEQPACKET) {
        return Err(Error::new(Kind::Usage, "usage_internal", vec![]));
    }
    sys::close_others(control.as_fd()).map_err(|error| failed("self-check", error))?;
    let signals = sys::signals(&[libc::SIGCHLD]).map_err(|error| failed("self-check", error))?;
    match receive::<ToSupervisor>(control.as_fd(), MAX_MESSAGE)? {
        None => return Ok(0),
        Some((ToSupervisor::Check { pins, masks }, files)) if files.is_empty() => {
            let checks = checks::measure(&pins, &masks)?;
            send(control.as_fd(), &FromSupervisor::Ready { checks }, &[])?;
        }
        Some(_) => return Err(wrong("the first message must be check")),
    }
    let supervisor = Supervisor {
        control,
        signals,
        running: HashMap::new(),
        used: HashSet::new(),
        groups: HashSet::new(),
        helpers: HashSet::new(),
        idle: true,
        env: Vec::new(),
        listened: false,
        listener: None,
        server_args: Vec::new(),
        server: None,
        x: XStatus::default(),
        renderer_at: Vec::new(),
        gpu_told: false,
        stopping: None,
    };
    supervisor.serve()
}

#[cfg(test)]
mod tests;
