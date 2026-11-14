//! ADR 3.5: one process per running unit; builds the sandbox, waits for its end, cleans up.
use super::args::{self, Given};
use super::plan::{self, Request};
use super::protocol::{FromKeeper, MAX_PACKET, Note, Tools, receive, send};
use super::{copies, network, sound, stage, tools, wayland};
use crate::error::{Args, Error, Kind, Result, Warning};
use crate::names::{decode, encode, encode_path};
use crate::policy::forbidden::io_failed;
use crate::policy::unit::{self, find_root};
use crate::store::lock::{self, Hold, Lock};
use crate::store::tags::Limit;
use crate::store::{grants, known};
use crate::sys;
use chain::{Limits, Sandbox, build_failed, no_system};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{
    AtFlags, CWD, FlockOperation, Mode, OFlags, flock, fstat, openat, statat, unlinkat,
};
use rustix::io::{Errno, fcntl_dupfd_cloexec, retry_on_intr};
use rustix::net::sockopt::socket_type;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use rustix::process::{Resource, getrlimit};
use rustix::stdio::dup2_stdin;
use serde::{Deserialize, Serialize};
use serve::{Keeper, Place, Program};
use std::ffi::OsString;
use std::fs::File;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod chain;
pub mod client;
mod compare;
mod finish;
mod processes;
mod serve;
mod xwayland;
pub(crate) use processes::wait_gone;

const VERSION: &str = include_str!("../../VERSION");
const HANDOVER: Duration = Duration::from_secs(10);
const LIMITS: Limits = Limits {
    stage: Duration::from_secs(5),
    ready: Duration::from_secs(10),
};
/// Descriptors besides those of the listed folders.
const RESERVE: u64 = 100;
const SOCKET: &str = "keeper.sock";

/// `file`, `on_c` and `args` in `%XX` form.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handover {
    version: String,
    file: String,
    on_c: Option<String>,
    args: Vec<String>,
    engine: Option<String>,
    once: bool,
    viewer: bool,
    expect: Option<String>,
}

/// Client side: starts the keeper and gives it `lock`; returns the channel to it.
/// `files`: 0, 1, 2 and, with a terminal, its other end.
pub fn start(request: &Request, files: &[BorrowedFd<'_>], lock: Lock) -> Result<OwnedFd> {
    hand_over(Command::new(own()?), request, files, lock)
}

fn hand_over(
    mut keeper: Command,
    request: &Request,
    files: &[BorrowedFd<'_>],
    lock: Lock,
) -> Result<OwnedFd> {
    let failed = |cause: std::io::Error| build_failed("keeper").because(cause);
    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    let (ours, theirs) =
        socketpair(AddressFamily::UNIX, kind, flags, None).map_err(|e| failed(e.into()))?;
    keeper
        .arg("__keeper")
        .current_dir("/")
        .stdin(theirs)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    sys::spawn(&mut keeper, &[]).map_err(failed)?;
    // Holds the other end of the channel: the keeper must be the only one.
    drop(keeper);
    let mut files = files.to_vec();
    files.insert(3, lock.file.as_fd());
    send(ours.as_fd(), &message(request), &files)?;
    Ok(ours)
}

fn message(request: &Request) -> Handover {
    let text = |text: &OsString| encode(text.as_bytes());
    Handover {
        version: VERSION.trim().into(),
        file: encode_path(&request.file),
        on_c: request.on_c.as_ref().map(text),
        args: request.args.iter().map(text).collect(),
        engine: request.engine.clone(),
        once: request.once,
        viewer: request.viewer,
        expect: request.expect.clone(),
    }
}

/// The path of the running binary, only if it still is this file.
fn own() -> Result<PathBuf> {
    still_there(Path::new("/proc/self/exe"))
}

fn still_there(exe: &Path) -> Result<PathBuf> {
    let path = std::fs::read_link(exe).map_err(|error| io_failed(exe, error))?;
    let file = |path: &Path| path.metadata().map(|file| (file.dev(), file.ino())).ok();
    let running = file(exe);
    if running.is_none() || running != file(&path) {
        return Err(replaced(&path));
    }
    Ok(path)
}

fn replaced(path: &Path) -> Error {
    io_failed(path, "it was replaced")
}

/// What ends every wait of a start: the client is gone, or a signal came.
struct Cancel<'a> {
    client: BorrowedFd<'a>,
    signals: BorrowedFd<'a>,
}

impl Cancel<'_> {
    /// Until `on` is readable; false after `until`.
    fn wait(&self, on: BorrowedFd<'_>, until: Instant) -> Result<bool> {
        let mut fds = [
            PollFd::from_borrowed_fd(on, PollFlags::IN),
            // A hangup is always reported; a message must not end the start.
            PollFd::from_borrowed_fd(self.client, PollFlags::empty()),
            PollFd::from_borrowed_fd(self.signals, PollFlags::IN),
        ];
        poll_until(&mut fds, until).map_err(|error| build_failed("keeper").because(error))?;
        let [on, client, signals] = fds.map(|fd| !fd.revents().is_empty());
        if client || signals {
            return Err(build_failed("keeper").because("the start was cancelled"));
        }
        Ok(on)
    }
}

pub fn poll_until(fds: &mut [PollFd<'_>], until: Instant) -> rustix::io::Result<usize> {
    retry_on_intr(|| {
        let left = until.saturating_duration_since(Instant::now());
        poll(fds, Some(&Timespec::try_from(left).unwrap_or_default()))
    })
}

/// `crcr __keeper`; descriptor 0 is the channel to the client.
pub fn main() -> Result<u8> {
    let usage =
        |cause: std::io::Error| Error::new(Kind::Usage, "usage_internal", vec![]).because(cause);
    let client = fcntl_dupfd_cloexec(std::io::stdin(), 3).map_err(|e| usage(e.into()))?;
    if socket_type(&client) != Ok(SocketType::SEQPACKET) {
        return Err(usage(std::io::ErrorKind::InvalidInput.into()));
    }
    sys::close_others(client.as_fd()).map_err(usage)?;
    let null = File::open("/dev/null").map_err(usage)?;
    dup2_stdin(null).map_err(|error| usage(error.into()))?;
    let signals = sys::signals(&[libc::SIGTERM, libc::SIGINT, libc::SIGHUP]).map_err(usage)?;
    let cancel = Cancel {
        client: client.as_fd(),
        signals: signals.as_fd(),
    };
    match build(&cancel) {
        Ok((keeper, program, ready)) => {
            keeper.run(client, &signals, program, ready);
            // The copy of a viewer that just ended, and any left over.
            copies::sweep();
            Ok(0)
        }
        Err(error) => {
            // `build` has released both locks. Best effort: a client that is gone needs no answer.
            let _ = send(client.as_fd(), &refused(&error), &[]);
            // The client must not wait for the sweep.
            drop(client);
            copies::sweep();
            Ok(error.exit(true))
        }
    }
}

fn refused(error: &Error) -> FromKeeper {
    let mut note = note(error.code, &error.args);
    let detail = error.detail.iter();
    note.args
        .extend(detail.map(|detail| ("detail".into(), detail.clone())));
    let exit = error.exit(true);
    FromKeeper::Refused { note, exit }
}

fn note(code: &str, args: &Args) -> Note {
    let args = args.iter();
    Note {
        code: code.into(),
        args: args
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect(),
    }
}

pub(crate) fn busy() -> Error {
    Error::new(Kind::Refused, "busy", vec![])
}

/// The request, the client's descriptors and `lock`.
fn handover(cancel: &Cancel<'_>) -> Result<(Request, Vec<OwnedFd>, Lock)> {
    let failed = || build_failed("control channel");
    if !cancel.wait(cancel.client, Instant::now() + HANDOVER)? {
        return Err(failed().because(Errno::TIMEDOUT));
    }
    let (message, mut files) =
        receive::<Handover>(cancel.client, MAX_PACKET)?.ok_or_else(failed)?;
    if message.version != VERSION.trim() {
        return Err(replaced(&own()?));
    }
    if !(4..=5).contains(&files.len()) {
        return Err(failed().because(format!("{} descriptors", files.len())));
    }
    let lock = Lock {
        file: files.remove(3),
    };
    let text = |text: &String| decode(text).map(OsString::from_vec).ok_or_else(failed);
    let request = Request {
        file: text(&message.file)?.into(),
        on_c: message.on_c.as_ref().map(text).transpose()?,
        args: message.args.iter().map(text).collect::<Result<_>>()?,
        engine: message.engine,
        once: message.once,
        viewer: message.viewer,
        expect: message.expect,
    };
    Ok((request, files, lock))
}

/// The runtime folder of `root`; `lock` must be its lock file, and held.
fn runtime_folder(root: BorrowedFd<'_>, lock: &Lock) -> Result<(PathBuf, OwnedFd)> {
    let path = lock::runtime(root)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let failed = |error: Errno| io_failed(&path, error);
    let dir = openat(CWD, &path, flags, Mode::empty()).map_err(failed)?;
    let given = fstat(&lock.file).map_err(failed)?;
    let same = statat(&dir, "lock", AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|file| (file.st_dev, file.st_ino) == (given.st_dev, given.st_ino));
    // Locking again through the same open file changes nothing.
    if !same || flock(&lock.file, FlockOperation::NonBlockingLockExclusive).is_err() {
        return Err(busy());
    }
    Ok((path, dir))
}

/// The runtime folder of `root` with `running`; a disposable run holds it alone.
fn held(root: BorrowedFd<'_>, lock: &Lock, once: bool) -> Result<(PathBuf, OwnedFd, Lock)> {
    let (path, runtime) = runtime_folder(root, lock)?;
    let hold = if once { Hold::Exclusive } else { Hold::Shared };
    let running = lock::running(runtime.as_fd(), hold)?.ok_or_else(busy)?;
    Ok((path, runtime, running))
}

/// The sandbox, its first program and whether that may start. After an error nothing is left; locals
/// go in reverse order, so `running` is released before `lock`.
fn build(cancel: &Cancel<'_>) -> Result<(Keeper, Program, Result<()>)> {
    let (request, files, lock) = handover(cancel)?;
    let viewer = request.viewer;
    let (plan, path, runtime, running) = if viewer {
        // Its folder is no sandbox: no root to find and nothing for `status` to list.
        let plan = plan::make(request)?;
        let (path, runtime, running) = held(plan.root.dir.as_fd(), &lock, false)?;
        (plan, path, runtime, running)
    } else {
        let root = find_root(&request.file)?;
        let (path, runtime, running) = held(root.dir.as_fd(), &lock, request.once)?;
        open_files(unit::folders(&root.tags).len() as u64, &root.path)?;
        let plan = plan::make_in(request, root, &grants::load()?)?;
        // Only now: a refused start must not record a folder that was swapped in.
        known::add(&plan.root.path)?;
        (plan, path, runtime, running)
    };
    let request = &plan.request;
    // Before anything starts: the network and the sound server run tools of their own.
    let checked = tools::bwrap().map_err(|bad| no_system(bad.to_string()))?;
    if request.once {
        client::overlays(&checked, LIMITS.stage)?;
    }
    let parts = plan.parts(true)?;

    let id = plan.unit.id.clone();
    let dir = lock::make(runtime.as_fd(), &id)?;
    let path = path.join(&id);
    // A dying sandbox of any unit may still write below the layer.
    processes::wait_gone(runtime.as_fd(), (!request.once).then_some(&id))?;
    let old = [SOCKET, stage::SOCKET, wayland::SOCKET];
    remove(dir.as_fd(), &path, &old)?;

    let no_net = (plan.unit.limits.iter()).any(|active| active.limit == Limit::NoNet);
    let mut network = if no_net {
        None
    } else {
        let folder = plan.root.path.join(&plan.unit.folder);
        let folder: PathBuf = folder.components().collect();
        Some(network::prepare(&encode_path(&folder))?)
    };
    let windowed = client::needs_window(&plan, &parts);
    let (display, no_display) = wayland::connect(dir.as_fd(), &id, windowed)?;
    // A viewer is never heard, so no sound server is started for it.
    let sound = (!viewer).then(|| sound::start(dir.as_fd(), &path, &checked));
    let heard = sound.as_ref().and_then(|sound| sound.as_ref().ok());
    let given = Given {
        sound: heard.map(|sound| sound.socket.as_path()),
        resolv_conf: network.as_ref().map(|network| network.resolv_conf.as_str()),
        wayland: display.as_ref().map(|display| display.socket.as_fd()),
    };
    let mut bwrap = args::build(&plan, &given)?;
    let tools = Tools {
        nft: network.as_ref().map(|network| encode_path(&network.nft)),
        bwrap: encode_path(&checked),
    };
    let mut env = std::mem::take(&mut bwrap.env);
    env.extend(parts.env.iter().cloned());
    let mut warnings = std::mem::take(&mut bwrap.warnings);
    if let Some(network) = &mut network {
        warnings.append(&mut network.warnings);
    }
    let no_window = no_display.as_ref().map(wayland::joiner_refusal);
    warnings.extend(no_display);
    if let Some(Err(reason)) = &sound {
        warnings.push(Warning {
            code: "silent",
            args: vec![("reason", reason.clone())],
        });
    }
    // Xwayland is a Wayland client: without that display there is none.
    let wanted = display.is_some() && parts.needs_xwayland;
    let xwayland = xwayland::prepare(wanted, &mut env, xwayland::version);
    let (unit, program) = client::describe(&plan, &parts, files);
    drop(plan);

    let own = own()?;
    let (listener, inode) = serve::listen(dir.as_fd(), &path)?;
    let mut sandbox = Sandbox::spawn(&path, &own, network).inspect_err(|_| {
        // Best effort: the next start removes it too.
        let _ = remove(dir.as_fd(), &path, &[SOCKET, wayland::SOCKET]);
    })?;
    sandbox.sound = sound.and_then(|sound| sound.ok());
    let ready = sandbox.ready(dir.as_fd(), &tools, bwrap, cancel, &LIMITS);
    let place = Place {
        runtime,
        dir,
        path,
        listener,
        inode,
        context: display.and_then(|display| display.context),
    };
    let mut keeper = Keeper::new(
        sandbox, place, unit, env, warnings, parts.stop, running, lock,
    );
    keeper.xwayland = xwayland;
    keeper.no_window = no_window;
    Ok((keeper, program, ready))
}

/// Every listed folder is an open descriptor for a while.
fn open_files(folders: u64, root: &Path) -> Result<()> {
    let hard = getrlimit(Resource::Nofile).maximum.unwrap_or(u64::MAX);
    if hard < folders + RESERVE {
        let args = vec![
            ("root", encode_path(root)),
            ("n", folders.to_string()),
            ("max", hard.saturating_sub(RESERVE).to_string()),
        ];
        return Err(Error::new(Kind::Refused, "too_many_folders", args));
    }
    stage::raise_open_files().map_err(|error| build_failed("keeper").because(error))
}

fn remove(dir: BorrowedFd<'_>, path: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        match unlinkat(dir, *name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => return Err(io_failed(&path.join(name), error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
