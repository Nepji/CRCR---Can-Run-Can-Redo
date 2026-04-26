//! The keeper of a running sandbox (ADR 3.3, 3.5). Clients, and all that comes from inside, are not trusted.
use super::chain::{Sandbox, build_failed};
use super::client::{self, limit_name};
use super::finish::{self, Abandoned};
use super::{SOCKET, VERSION, busy, note, poll_until, processes, refused, remove};
use crate::engines::Parts;
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::plan::Plan;
use crate::launch::protocol::{
    Access, FromClient, FromKeeper, FromSupervisor, MAX_HOSTILE, MAX_PACKET, Note, Notice,
    ToSupervisor, receive, send,
};
use crate::launch::stage;
use crate::names::{decode, encode_path};
use crate::policy::forbidden::io_failed;
use crate::store::lock::{self, Lock};
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{AtFlags, OFlags, fcntl_getfl, fcntl_setfl, statat};
use rustix::io::Errno;
use rustix::net::sockopt::socket_peercred;
use rustix::net::{
    AddressFamily, SocketFlags, SocketType, accept_with, bind, listen as start_listening,
    socket_with,
};
use rustix::process::geteuid;
use std::collections::BTreeMap;
use std::mem::take;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// For programs that end by themselves once asked.
const GRACE: u32 = 5000;
const LOCK_WAIT: Duration = Duration::from_secs(20);
const LOCK_STEP: Duration = Duration::from_millis(50);
/// Until the first message of a client.
const SILENT: Duration = Duration::from_secs(5);
/// How many may be silent at a time; those with a program do not count, or `stop` could be shut out.
const CLIENTS: usize = 64;
const LONG: Duration = Duration::from_secs(3600);

/// The unit's names on the host.
pub(super) struct Place {
    pub runtime: OwnedFd,
    pub dir: OwnedFd,
    pub path: PathBuf,
    pub listener: OwnedFd,
    /// Of `keeper.sock`.
    pub inode: u64,
}

/// What a join must agree with, and what `info` tells.
pub(super) struct Known {
    id: String,
    folder: String,
    engine: String,
    limits: Vec<String>,
    access: Option<Access>,
    /// For a program that ends with an error.
    hints: Vec<Note>,
}

/// Texts in `%XX` form.
pub(super) struct Program {
    name: String,
    argv: Vec<String>,
    cwd: String,
    /// 0, 1, 2 and, with a terminal, its other end.
    files: Vec<OwnedFd>,
}

struct Client {
    channel: OwnedFd,
    joined: bool,
    /// Kept after the program has ended.
    job: Option<u32>,
    terminal: Option<OwnedFd>,
    /// None: it has said something.
    silent_until: Option<Instant>,
}

struct Job {
    name: String,
    started: bool,
}

pub(super) struct Keeper {
    sandbox: Sandbox,
    place: Place,
    unit: Known,
    env: Vec<(String, String)>,
    warnings: Vec<Warning>,
    stop_argv: Vec<String>,
    running: Option<Lock>,
    lock: Option<Lock>,
    clients: Vec<Client>,
    jobs: BTreeMap<u32, Job>,
    last_job: u32,
    abandoned: Vec<Abandoned>,
    noticed: Vec<Notice>,
    /// Some: `pasta` has ended; true: the sandbox goes on without it.
    net_lost: Option<bool>,
    /// Nothing has started since the supervisor said so.
    idle: bool,
    /// The grace of an ending that no join can hold up.
    stop: Option<u32>,
    ending_since: Option<Instant>,
    /// What clients with a program hear at the end instead of `stopped`.
    failed: Option<Error>,
    /// What an ending has left behind.
    stuck: Option<String>,
}

pub(super) fn listen(dir: BorrowedFd<'_>, path: &Path) -> Result<(OwnedFd, u64)> {
    let failed = |error: Errno| io_failed(&path.join(SOCKET), error);
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let listener = socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, flags, None);
    let listener = listener.map_err(failed)?;
    bind(&listener, &stage::address(dir, SOCKET).map_err(failed)?).map_err(failed)?;
    start_listening(&listener, 64).map_err(failed)?;
    let file = statat(dir, SOCKET, AtFlags::SYMLINK_NOFOLLOW).map_err(failed)?;
    Ok((listener, file.st_ino))
}

pub(super) fn describe(plan: &Plan, parts: &Parts, files: Vec<OwnedFd>) -> (Known, Program) {
    let FromClient::Join {
        program,
        argv,
        cwd,
        engine,
        limits,
        access,
    } = client::join(plan, parts)
    else {
        unreachable!()
    };
    let full = |path: &Path| {
        let path: PathBuf = plan.root.path.join(path).components().collect();
        encode_path(&path)
    };
    let hints = plan.unit.limits.iter().map(|active| {
        let args = [
            ("limit", limit_name(active.limit).into()),
            ("folder", full(&active.from)),
        ];
        Note {
            code: "hint_possible".into(),
            args: args.map(|(name, value)| (name.to_string(), value)).into(),
        }
    });
    let unit = Known {
        id: plan.unit.id.clone(),
        folder: full(&plan.unit.folder),
        engine,
        limits,
        access,
        hints: hints.collect(),
    };
    let program = Program {
        name: program,
        argv,
        cwd,
        files,
    };
    (unit, program)
}

impl Keeper {
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        sandbox: Sandbox,
        place: Place,
        unit: Known,
        env: Vec<(String, String)>,
        warnings: Vec<Warning>,
        stop_argv: Vec<String>,
        running: Lock,
        lock: Lock,
    ) -> Keeper {
        Keeper {
            sandbox,
            place,
            unit,
            env,
            warnings,
            stop_argv,
            running: Some(running),
            lock: Some(lock),
            clients: vec![],
            jobs: BTreeMap::new(),
            last_job: 0,
            abandoned: vec![],
            noticed: vec![],
            net_lost: None,
            idle: true,
            stop: None,
            ending_since: None,
            failed: None,
            stuck: None,
        }
    }

    /// Until the sandbox has ended. `ready`: whether the first program may start.
    pub fn run(mut self, client: OwnedFd, signals: &OwnedFd, program: Program, ready: Result<()>) {
        let first = Client {
            channel: client,
            joined: false,
            job: None,
            terminal: None,
            silent_until: None,
        };
        match ready {
            Ok(()) => {
                self.lock = None;
                self.start(first, program);
                for warning in take(&mut self.warnings) {
                    let note = note(warning.code, &warning.args);
                    self.tell(|_| true, &FromKeeper::Warning { note });
                }
            }
            Err(error) => {
                self.failed = Some(error);
                self.stop = Some(GRACE);
                self.clients.push(Client {
                    job: Some(0),
                    ..first
                });
            }
        }
        while !self.step(signals) {}
    }

    fn ending(&self) -> bool {
        self.stop.is_some() || self.stuck.is_none() && self.idle && self.jobs.is_empty()
    }

    /// True once everything has ended.
    fn step(&mut self, signals: &OwnedFd) -> bool {
        // What was left behind has ended by itself.
        if self.stuck.is_some()
            && self.sandbox.control.is_none()
            && finish::left(&self.sandbox).is_empty()
        {
            self.stop = Some(0);
        }
        if !self.ending() {
            self.ending_since = None;
            self.turn(signals, LONG);
            return false;
        }
        let since = *self.ending_since.get_or_insert_with(Instant::now);
        if self.lock.is_none() {
            let runtime = self.place.runtime.as_fd();
            self.lock = lock::take(runtime, "lock", Duration::ZERO).ok();
        }
        if self.lock.is_none() {
            if since.elapsed() < LOCK_WAIT {
                self.turn(signals, LOCK_STEP);
                return false;
            }
            self.stop.get_or_insert(GRACE);
        }
        // Who joins holds `lock` until the answer, so with it nobody can come after this.
        self.queued(signals);
        if !self.ending() {
            self.lock = None;
            return false;
        }
        self.close(signals)
    }

    /// What has come already; a client that never stops sending cannot hold up the end.
    fn queued(&mut self, signals: &OwnedFd) {
        for _ in 0..100 {
            if !self.turn(signals, Duration::ZERO) {
                break;
            }
        }
    }

    fn close(&mut self, signals: &OwnedFd) -> bool {
        let grace = *self.stop.get_or_insert(GRACE);
        let (sandbox, argv) = (&mut self.sandbox, &self.stop_argv);
        let done = finish::end(sandbox, grace, argv, &mut self.abandoned);
        // How the programs ended when they were asked to.
        for message in take(&mut self.sandbox.last) {
            if self.heard(message).is_none() {
                break;
            }
        }
        if let Err(what) = done {
            self.stuck = Some(what);
            self.stop = None;
            self.ending_since = None;
            self.lock = None;
            let answer = refused(&self.stop_failed());
            for client in take(&mut self.clients) {
                let _ = send(client.channel.as_fd(), &answer, &[]);
                self.leave(client);
            }
            return false;
        }
        // Before the listener is closed: a name without a keeper would allow a second start. Without
        // `lock` the names may belong to that start already.
        let place = &self.place;
        let ours = || {
            statat(&place.dir, SOCKET, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|file| file.st_ino == place.inode)
        };
        if self.lock.is_some() || ours() {
            let names = [stage::SOCKET, SOCKET, processes::RECORD];
            // Best effort: the next start removes them too.
            let _ = remove(place.dir.as_fd(), &place.path, &names);
        }
        self.queued(signals);
        self.running = None;
        self.lock = None;
        for client in take(&mut self.clients) {
            let answer = match (&self.failed, client.job) {
                (Some(error), Some(_)) => refused(error),
                _ => FromKeeper::Stopped {},
            };
            let _ = send(client.channel.as_fd(), &answer, &[]);
        }
        true
    }

    fn room(&self) -> bool {
        let silent = self.clients.iter().filter(|c| c.silent_until.is_some());
        silent.count() < CLIENTS
    }

    fn stop_failed(&self) -> Error {
        let what = self.stuck.clone().unwrap_or_default();
        let args = vec![("folder", self.unit.folder.clone()), ("what", what)];
        let error = Error::new(Kind::Failed, "stop_failed", args);
        match &self.failed {
            Some(cause) => error.because(cause.code),
            None => error,
        }
    }

    /// Waits once and takes at most one message of each; false: nothing came.
    fn turn(&mut self, signals: &OwnedFd, wait: Duration) -> bool {
        // Left out while there is no room, or it would be ready all the time.
        let mut room = PollFlags::empty();
        room.set(PollFlags::IN, self.room());
        // One that has ended stays readable, so only the others.
        let left = if self.stuck.is_some() {
            finish::left(&self.sandbox)
        } else {
            vec![]
        };
        let mut fds = vec![
            PollFd::new(&self.place.listener, room),
            PollFd::new(signals, PollFlags::IN),
        ];
        fds.extend((self.clients.iter()).map(|c| PollFd::new(&c.channel, PollFlags::IN)));
        fds.extend(self.abandoned.iter().map(Abandoned::watch));
        fds.extend((self.sandbox.control.iter()).map(|fd| PollFd::new(fd, PollFlags::IN)));
        fds.extend(left.iter().map(|pidfd| PollFd::new(*pidfd, PollFlags::IN)));
        // Not while stuck: then it can be in `left`, which nobody reads.
        let watched = self.sandbox.network.is_some()
            && self.net_lost.is_none()
            && self.stuck.is_none()
            && !self.ending();
        fds.extend(watched.then(|| PollFd::new(&self.sandbox.pidfd, PollFlags::IN)));
        let silent = self.clients.iter().filter_map(|c| c.silent_until);
        let until = silent.fold(Instant::now() + wait, Instant::min);
        let came = match poll_until(&mut fds, until) {
            Ok(count) => count > 0,
            Err(_) => {
                self.broken();
                std::thread::sleep(LOCK_STEP);
                return false;
            }
        };
        let ready: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        let mut ready = ready.into_iter();
        let mut next = || ready.next() == Some(true);
        let (listener, signal) = (next(), next());
        let clients: Vec<_> = (take(&mut self.clients).into_iter())
            .map(|client| (client, next()))
            .collect();
        self.abandoned
            .retain_mut(|terminal| !next() || terminal.step());
        let inside = self.sandbox.control.is_some() && next();
        let pasta_ended = watched && next();
        for (client, ready) in clients {
            if ready {
                self.hear(client);
            } else if client
                .silent_until
                .is_none_or(|until| Instant::now() < until)
            {
                self.clients.push(client);
            }
        }
        if inside {
            self.inside();
        }
        if pasta_ended {
            self.pasta_ended();
        }
        while signal && matches!(sys::next_signal(signals.as_fd()), Ok(Some(_))) {
            self.stop.get_or_insert(GRACE);
        }
        while listener && self.room() {
            let channel = match accept_with(&self.place.listener, SocketFlags::CLOEXEC) {
                Ok(channel) => channel,
                Err(Errno::AGAIN) => break,
                Err(_) => {
                    // As without free descriptors: the listener stays ready.
                    std::thread::sleep(LOCK_STEP);
                    break;
                }
            };
            if socket_peercred(&channel).is_ok_and(|peer| peer.uid == geteuid()) {
                self.clients.push(Client {
                    channel,
                    joined: true,
                    job: None,
                    terminal: None,
                    silent_until: Some(Instant::now() + SILENT),
                });
            }
        }
        came
    }
}

mod talk;
#[cfg(test)]
mod tests;
