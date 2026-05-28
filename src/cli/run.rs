use crate::cli::out::Out;
use crate::cli::status::keepers;
use crate::cli::tag::edit::locked;
use crate::engines::{self, Engine, Installed};
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::copies;
use crate::launch::io::{self, Io};
use crate::launch::keeper::{self, client, poll_until};
use crate::launch::plan::{self, Plan, Request};
use crate::launch::protocol::{FromClient, FromKeeper, MAX_PACKET, receive, send};
use crate::launch::wayland;
use crate::names::encode_path;
use crate::policy::forbidden::{typed, unresolved};
use crate::policy::unit::find_root;
use crate::store::grants;
use crate::store::lock::{self, Hold, Lock};
use crate::sys;
use libc::{SIGCONT, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP, SIGTTOU, SIGWINCH};
use rustix::event::{PollFd, PollFlags};
use serde_json::json;
use std::collections::BTreeMap;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

const ENDING: [i32; 4] = [SIGINT, SIGTERM, SIGQUIT, SIGHUP];
/// Not SIGTTIN: `Io` stops this process with it.
const OTHERS: [i32; 4] = [SIGWINCH, SIGTSTP, SIGCONT, SIGTTOU];
const FIRST: Duration = Duration::from_secs(40);
const JOINER: Duration = Duration::from_secs(15);

/// `show`: `--plan`.
pub fn run(mut request: Request, show: bool, out: &mut Out) -> Result<u8> {
    if !engines::on_c(&request.file) {
        return launch(request, show, out);
    }
    // The only place that decides it; from here on `file` is harmless to resolve.
    let program = std::mem::replace(&mut request.file, ".".into());
    request.on_c = Some(program.into());
    launch(request, show, out).map_err(|error| match error.code {
        "not_in_sandbox" => Error::new(Kind::Refused, "drive_c_where", vec![]),
        _ => error,
    })
}

fn launch(mut request: Request, show: bool, out: &mut Out) -> Result<u8> {
    if show {
        plan::make(request)?.show(out);
        return Ok(0);
    }
    copies::sweep();
    let path = typed(&request.file);
    request.file = std::fs::canonicalize(&path).map_err(|error| unresolved(&path, error))?;
    let (root, runtime, lock) = locked(find_root(&request.file)?)?;
    let plan = plan::make_in(request, root, &grants::load()?)?;
    start(plan, runtime, lock, out)
}

/// Everything after the plan; `lock` is that of the runtime folder.
pub(super) fn start(plan: Plan, runtime: OwnedFd, lock: Lock, out: &mut Out) -> Result<u8> {
    let (request, program) = (&plan.request, plan.request.program());
    plan.parts(true)?;
    free(&runtime, &plan.root.path, request.once)?;

    let (input, output, errors) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    // The events have the output for themselves.
    let output = if out.json() {
        errors.as_fd()
    } else {
        output.as_fd()
    };
    let (given, mut io) = io::prepare([input.as_fd(), output, errors.as_fd()])?;
    let signals = sys::signals(&[ENDING, OTHERS].concat()).map_err(|error| broken(&error))?;
    let files: Vec<BorrowedFd> = (given.files.iter())
        .chain(&given.other_end)
        .map(AsFd::as_fd)
        .collect();
    // Nobody is there after `free`, and nothing may be joined.
    let found = if request.once {
        None
    } else {
        client::find(runtime.as_fd(), &plan.unit.id, &plan.root.path)?
    };
    let (channel, lock) = if let Some(channel) = found {
        let join = client::join(&plan, &plan.parts(false)?, wayland::desktop());
        send(channel.as_fd(), &join, &files)?;
        (channel, Some(lock))
    } else {
        (keeper::start(request, &files, lock)?, None)
    };
    // An open copy would hide the end of the output.
    drop(files);
    drop(given);
    for warning in &plan.warnings {
        out.warning(warning);
    }
    let unit = encode_path(&plan.unit.folder);
    let limit = if lock.is_some() { JOINER } else { FIRST };
    let ended = follow(channel, &signals, &mut io, lock, limit, &unit, out);
    // The settings of the terminal are back before anything is printed.
    drop(io);
    let (code, signal, mut hints) = match ended? {
        Ended::Cancelled(signal) => return Ok(after(signal)),
        Ended::Exited(code, signal, hints) => (code, signal, hints),
    };
    let limited = !plan.unit.limits.is_empty();
    let installed = || engines::installed().unwrap_or_default();
    hints.extend(other_engine(
        &plan.engine,
        program,
        limited,
        code,
        installed,
    ));
    let notes = hints.iter().map(|hint| {
        let args: BTreeMap<_, _> = hint.args.iter().cloned().collect();
        json!({ "code": hint.code, "args": args })
    });
    let notes: Vec<_> = notes.collect();
    out.event(
        "exited",
        json!({ "code": code, "signal": signal, "hints": notes }),
    );
    for hint in &hints {
        out.warning(hint);
    }
    Ok(signal.map_or(code.unwrap_or_default() as u8, after))
}

/// A disposable run shares its root with nothing. Given back at once: the keeper takes it again,
/// and `lock` stays held meanwhile.
fn free(runtime: &OwnedFd, root: &Path, once: bool) -> Result<()> {
    let hold = if once { Hold::Exclusive } else { Hold::Shared };
    if lock::running(runtime.as_fd(), hold)?.is_some() {
        return Ok(());
    }
    let programs = keepers::close_first(runtime.as_fd(), root)?;
    let args = vec![("programs", programs), ("root", encode_path(root))];
    Err(Error::new(Kind::Refused, "running", args))
}

/// What a program without limits is told after its own error. Nothing after a signal, which `stop` uses,
/// after 125, which the script of the engine explains itself, or after 130, its end by Ctrl+C.
fn other_engine(
    engine: &Installed,
    program: &Path,
    limited: bool,
    code: Option<i32>,
    installed: impl FnOnce() -> Vec<Installed>,
) -> Option<Warning> {
    code.filter(|code| !limited && !matches!(code, 0 | 125 | 130))?;
    // Each engine has a drive C: of its own, and only Wine takes the other kinds.
    let name = program.as_os_str().as_bytes();
    if engines::on_c(program) || !name.to_ascii_lowercase().ends_with(b".exe") {
        return None;
    }
    let other = match engine.engine {
        Engine::Wine if !name.contains(&b'"') => "proton",
        Engine::Proton(_) => "wine",
        _ => return None,
    };
    let wine = other == "wine";
    let found = installed();
    let found = found.iter().any(|one| (one.engine == Engine::Wine) == wine);
    found.then(|| Warning {
        code: "hint_other_engine",
        args: vec![("engine", other.into()), ("file", encode_path(program))],
    })
}

fn after(signal: i32) -> u8 {
    (128 + signal) as u8
}

fn broken(cause: &dyn std::fmt::Display) -> Error {
    let args = vec![("part", "keeper".to_string())];
    Error::new(Kind::Failed, "build_failed", args).because(cause)
}

fn busy() -> Error {
    Error::new(Kind::Refused, "busy", vec![])
}

#[derive(Debug)]
enum Ended {
    /// By this signal, before the program ran.
    Cancelled(i32),
    Exited(Option<i32>, Option<i32>, Vec<Warning>),
}

/// From the request to the end of the program. A joiner holds `lock` until it is answered.
fn follow(
    channel: OwnedFd,
    signals: &OwnedFd,
    io: &mut Io,
    mut lock: Option<Lock>,
    limit: Duration,
    unit: &str,
    out: &mut Out,
) -> Result<Ended> {
    let until = Instant::now() + limit;
    let mut started = false;
    let mut cancelled = None;
    let mut exited = None;
    loop {
        let mut fds = vec![PollFd::new(signals, PollFlags::IN)];
        if exited.is_none() {
            fds.push(PollFd::new(&channel, PollFlags::IN));
        }
        io.watch(&mut fds);
        let next = if cancelled.is_some() {
            Instant::now()
        } else if started {
            Instant::now() + Duration::from_secs(3600)
        } else {
            until
        };
        let count = poll_until(&mut fds, next).map_err(|error| broken(&error))?;
        if count == 0 && !started && cancelled.is_none() {
            return Err(match lock {
                Some(_) => busy(),
                None => broken(&"no answer"),
            });
        }
        // Before the next `step`: after a stop the settings must be right again.
        let mut leave = false;
        while let Some(signal) = sys::next_signal(signals.as_fd()).map_err(|e| broken(&e))? {
            let ends = ENDING.contains(&signal);
            if ends && !started {
                cancelled = Some(signal);
                break;
            }
            // Stopped, it would keep every other command from the root.
            if signal == SIGTSTP && lock.is_some() {
                continue;
            }
            leave |= ends && exited.is_some();
            if let Some(signal) = io.signal(signal)
                && started
                && exited.is_none()
            {
                // A keeper that is gone shows itself below.
                let _ = send(channel.as_fd(), &FromClient::Signal { signal }, &[]);
            }
        }
        // Only now: a signal can have stopped this process for long, and the program may run already.
        let mut fds = [PollFd::new(&channel, PollFlags::IN)];
        let message = exited.is_none()
            && poll_until(&mut fds, Instant::now()).map_err(|error| broken(&error))? > 0;
        if let Some(signal) = cancelled.filter(|_| !message) {
            return Ok(Ended::Cancelled(signal));
        }
        if message {
            let message = receive::<FromKeeper>(channel.as_fd(), MAX_PACKET);
            let message = message.map_err(|error| broken(&error.detail.unwrap_or_default()))?;
            match message.map(|(message, _)| message) {
                Some(FromKeeper::Started { joined }) if !started => {
                    started = true;
                    lock = None;
                    out.event("started", json!({ "unit": unit, "joined": joined }));
                    io.enter();
                    if let Some(signal) = cancelled.take() {
                        let _ = send(channel.as_fd(), &FromClient::Signal { signal }, &[]);
                    }
                }
                Some(FromKeeper::Warning { note }) => {
                    io.beside(|| out.warning(&client::warning(note)));
                }
                Some(FromKeeper::Exited {
                    code,
                    signal,
                    hints,
                }) if started => {
                    let hints = hints.into_iter().map(client::warning).collect();
                    exited = Some((code, signal, hints));
                    io.ended();
                }
                // The sandbox was ended before the program could say how it went.
                Some(FromKeeper::Stopped {}) if started => {
                    exited = Some((None, Some(libc::SIGKILL), vec![]));
                    io.ended();
                }
                Some(FromKeeper::Stopped {}) => return Err(busy()),
                Some(FromKeeper::Refused { note, .. }) => return Err(client::told(note)),
                None => return Err(broken(&"it has ended")),
                Some(_) => return Err(broken(&"wrong answer")),
            }
        }
        io.step();
        if (leave || io.done())
            && let Some((code, signal, hints)) = exited.take()
        {
            return Ok(Ended::Exited(code, signal, hints));
        }
    }
}

#[cfg(test)]
mod tests;
