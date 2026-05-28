//! What a command says to a keeper, and how it finds one.
use super::chain::build_failed;
use super::serve::{Known, Program};
use super::{SOCKET, VERSION, busy, poll_until};
use crate::engines::{self, Parts};
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::plan::{Plan, engine_name};
use crate::launch::protocol::{FromClient, FromKeeper, MAX_MESSAGE, Note, receive, send};
use crate::launch::{stage, tools};
use crate::names::{encode, encode_path};
use crate::store::tags::Limit;
use crate::texts;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{Mode, OFlags, openat};
use rustix::io::Errno;
use rustix::net::sockopt::socket_peercred;
use rustix::net::{AddressFamily, SocketFlags, SocketType, connect, socket_with};
use rustix::process::geteuid;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ANSWER: Duration = Duration::from_secs(2);

/// The channel to a keeper and the programs it runs.
type Answer = (OwnedFd, Vec<String>);

/// The channel to the keeper of a unit; None: it has none. The caller holds the root's `lock`.
pub fn find(runtime: BorrowedFd<'_>, unit: &str, root: &Path) -> Result<Option<OwnedFd>> {
    Ok(info(runtime, unit, root)?.map(|(channel, _)| channel))
}

/// `find` with what the keeper said. Without `lock` the keeper may be starting or ending.
pub fn info(runtime: BorrowedFd<'_>, unit: &str, root: &Path) -> Result<Option<Answer>> {
    let failed = |error: Errno| busy().because(error);
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = match openat(runtime, unit, flags, Mode::empty()) {
        Err(Errno::NOENT) => return Ok(None),
        dir => dir.map_err(failed)?,
    };
    // Non-blocking: a full queue must not hold the command up.
    let (kind, flags) = (
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
    );
    let channel = socket_with(AddressFamily::UNIX, kind, flags, None).map_err(failed)?;
    let at = stage::address(dir.as_fd(), SOCKET).map_err(failed)?;
    match connect(&channel, &at) {
        Err(Errno::NOENT | Errno::CONNREFUSED) => return Ok(None),
        done => done.map_err(failed)?,
    }
    if socket_peercred(&channel).map_err(failed)?.uid != geteuid() {
        return Err(failed(Errno::PERM));
    }
    ask(channel, root).map(Some)
}

/// Only a keeper of this very version understands what follows.
fn ask(channel: OwnedFd, root: &Path) -> Result<Answer> {
    send(channel.as_fd(), &FromClient::Info {}, &[]).map_err(|_| busy())?;
    let mut fds = [PollFd::new(&channel, PollFlags::IN)];
    if !matches!(poll_until(&mut fds, Instant::now() + ANSWER), Ok(1..)) {
        return Err(busy());
    }
    match receive::<FromKeeper>(channel.as_fd(), MAX_MESSAGE) {
        Ok(Some((
            FromKeeper::Info {
                version, programs, ..
            },
            files,
        ))) if version == VERSION.trim() && files.is_empty() => Ok((channel, programs)),
        // It has just ended.
        Ok(None) => Err(busy()),
        _ => {
            let args = vec![("root", encode_path(root))];
            Err(Error::new(Kind::Refused, "busy_version", args))
        }
    }
}

/// Without the option nothing may start, rather than a run that lasts.
pub(super) fn overlays(bwrap: &Path, limit: Duration) -> Result<()> {
    let help = tools::ask(bwrap, &["--help"], limit)?.stdout;
    let found = String::from_utf8_lossy(&help).contains("--tmp-overlay");
    let missing = || Error::new(Kind::System, "once_missing", vec![]);
    found.then_some(()).ok_or_else(missing)
}

/// What a program needs and expects of the sandbox; the keeper compares it with its own.
pub fn join(plan: &Plan, parts: &Parts, desktop: bool) -> FromClient {
    let mut limits: Vec<String> = (plan.unit.limits.iter())
        .map(|active| limit_name(active.limit).into())
        .collect();
    limits.sort();
    FromClient::Join {
        program: encode_path(plan.request.program()),
        argv: (parts.argv.iter())
            .map(|arg| encode(arg.as_bytes()))
            .collect(),
        cwd: encode_path(&plan.cwd()),
        engine: engine_name(&plan.engine.engine),
        limits,
        access: plan.access(),
        window: desktop && needs_window(plan, parts),
    }
}

/// Of a first start and of a join alike.
pub(super) fn needs_window(plan: &Plan, parts: &Parts) -> bool {
    parts.needs_display || engines::needs_window(&plan.engine, plan.request.program())
}

pub(super) fn describe(plan: &Plan, parts: &Parts, files: Vec<OwnedFd>) -> (Known, Program) {
    let FromClient::Join {
        program,
        argv,
        cwd,
        engine,
        limits,
        access,
        window: _,
    } = join(plan, parts, false)
    else {
        unreachable!()
    };
    let full = |path: &Path| {
        let path: PathBuf = plan.root.path.join(path).components().collect();
        encode_path(&path)
    };
    // A viewer's limit names its hidden copy folder, which helps nobody.
    let named = plan.unit.limits.iter().filter(|_| !plan.request.viewer);
    let hints = named.map(|active| {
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
        once: plan.request.once,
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

pub(super) fn limit_name(limit: Limit) -> &'static str {
    match limit {
        Limit::NoNet => "no-net",
        Limit::NoShare => "no-share",
    }
}

/// A note of the keeper. The names of its places are leaked: a few in a short-lived command.
pub fn told(note: Note) -> Error {
    let Some(code) = texts::known(&note.code) else {
        return build_failed("keeper").because(note.code);
    };
    let mut error = Error::new(Kind::Failed, code, vec![]);
    for (name, value) in note.args {
        if name == "detail" {
            error.detail = Some(value);
        } else {
            error.args.push((name.leak(), value));
        }
    }
    error
}

pub fn warning(note: Note) -> Warning {
    let Error { code, args, .. } = told(note);
    Warning { code, args }
}

#[cfg(test)]
mod tests;
