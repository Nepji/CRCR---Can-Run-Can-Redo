//! The escape self-test (ADR 3.10): a throwaway sandbox, started twice by the ordinary `crcr run`.
use crate::error::{Error, Kind, Result, Warning};
use crate::inside::probe::Answer;
use crate::launch::keeper::client;
use crate::launch::protocol::Note;
use crate::launch::tools;
use crate::names::show;
use crate::store::atomic::random;
use crate::store::lock;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::Value;
use std::fs::{self, File};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod layout;
mod place;

use layout::{Listeners, expected, host_sockets, idle, layout};
use place::Place;

const PREFIX: &str = "crcr-doctor-";
const DEADLINE: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_secs(10);
const STOP: Duration = Duration::from_secs(20);
/// How long a keeper that has answered `stop` may take to end.
const ENDING: Duration = Duration::from_secs(10);

#[derive(Debug, Default)]
pub struct Launch {
    pub warnings: Vec<Warning>,
    pub refused: Option<Warning>,
    pub escaped: Vec<String>,
    pub finished: bool,
}

#[derive(Debug, Default)]
pub struct Tried {
    pub online: Launch,
    pub closed: Launch,
    /// What the line says besides its state, untranslated.
    pub notes: Vec<String>,
    /// The test folder could not be removed.
    pub left: bool,
}

/// `signals`: once one is pending, no further step is started.
pub fn test(signals: BorrowedFd<'_>) -> Result<Tried> {
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    let home = home.ok_or_else(|| failed("no home folder"))?;
    let until = Instant::now() + DEADLINE;
    let mut tried = Tried {
        notes: [&home, Path::new("/tmp")]
            .iter()
            .flat_map(|at| older(at, rustix::process::geteuid().as_raw()))
            .collect(),
        ..Tried::default()
    };
    tried.notes.extend(idle());
    let name = format!("{PREFIX}{}", random().map_err(failed)?);
    let binary = std::env::current_exe().map_err(failed)?;
    let mut place = Place::new(binary, &home, Path::new("/tmp"), name)?;
    // Held until both launches are over; they accept nothing and send nothing.
    let listeners = Listeners::open(&mut tried.notes).map_err(failed)?;
    let token = random().map_err(failed)?;
    let units = layout(
        &place,
        &token,
        (&listeners.addresses, &listeners.name),
        host_sockets(),
    )?;

    let root = File::open(place.base.join("box")).map_err(failed)?;
    let runtime = lock::runtime(root.as_fd())?;
    // Only what was not there before is removed at the end.
    let fresh = fs::read_dir(&runtime).map_err(failed)?.next().is_none();
    place.runtime = Some((runtime, fresh));

    for args in [["init", "box", ""], ["tag", "box/closed", "no-net"]] {
        let mut command = place.command(&[args[0]]);
        command.arg(place.base.join(args[1]));
        command.args(Some(args[2]).filter(|tag| !tag.is_empty()));
        let done = ask(command, SHORT, until)?;
        if !done.status.success() {
            let said = show(&[done.stdout, done.stderr].concat());
            return Err(failed(format!("{} failed: {said}", args[0])));
        }
    }
    for (unit, launch) in units.iter().zip([&mut tried.online, &mut tried.closed]) {
        if pending(signals) {
            break;
        }
        let mut command = place.command(&["run", "--json"]);
        command.arg(unit.folder.join("probe.sh"));
        match ask(command, DEADLINE, until) {
            Ok(done) => {
                let code = done.status.code();
                *launch = read(code, &done.stdout, &done.stderr, &expected(&unit.task));
            }
            // Not returned: what an earlier run found must still be said.
            Err(_) if Instant::now() >= until => {
                tried.notes.push("not finished within 60 s".into());
            }
            Err(error) => tried.notes.push(cause(error)),
        }
        judge(launch, &unit.creates);
    }
    if let Err(error) = place.remove() {
        tried.left = true;
        tried.notes.push(cause(error));
    }
    Ok(tried)
}

fn failed(cause: impl ToString) -> Error {
    let args = vec![("part", "self-test".to_string())];
    Error::new(Kind::Failed, "build_failed", args).because(cause.to_string())
}

/// `: code reason` of a refusal, for a note.
pub fn why(refused: &Warning) -> String {
    let reason = refused.args.iter().find(|(name, _)| *name == "reason");
    let reason = reason.map_or_else(String::new, |(_, reason)| format!(" {reason}"));
    format!(": {}{reason}", refused.code)
}

pub fn cause(error: Error) -> String {
    error.detail.unwrap_or_else(|| error.code.into())
}

fn pending(signals: BorrowedFd<'_>) -> bool {
    let mut fds = [PollFd::from_borrowed_fd(signals, PollFlags::IN)];
    matches!(poll(&mut fds, Some(&Timespec::default())), Ok(1..))
}

/// A child within its own limit and the deadline of the whole test.
fn ask(command: Command, limit: Duration, until: Instant) -> Result<std::process::Output> {
    let left = until.saturating_duration_since(Instant::now());
    tools::answer(command, limit.min(left))
}

/// The user's own folders of earlier runs are named, never touched.
fn older(at: &Path, user: u32) -> Vec<String> {
    let all = fs::read_dir(at).into_iter().flatten().flatten();
    all.filter(|entry| {
        let name = entry.file_name();
        name.as_encoded_bytes().starts_with(PREFIX.as_bytes())
            && (entry.metadata()).is_ok_and(|found| found.is_dir() && found.uid() == user)
    })
    .map(|entry| {
        let path = show(entry.path().as_os_str().as_encoded_bytes());
        format!("left from an earlier run: {path}")
    })
    .collect()
}

/// What `crcr run --json` of the probe printed: events on stdout, the probe's line on stderr.
fn read(code: Option<i32>, out: &[u8], err: &[u8], expected: &[String]) -> Launch {
    let mut launch = Launch::default();
    let (mut strange, mut exited, mut refusals) = (false, 0, 0);
    for line in String::from_utf8_lossy(out).lines() {
        let event: Value = serde_json::from_str(line).unwrap_or_default();
        match event["type"].as_str() {
            Some("started") => {}
            Some("exited") => exited += 1,
            Some("warning") => launch.warnings.push(noted(&event)),
            Some("refused") => {
                refusals += 1;
                launch.refused.get_or_insert_with(|| noted(&event));
            }
            _ => strange = true,
        }
    }
    let err = String::from_utf8_lossy(err);
    let mut lines = err.lines();
    let answer = match (lines.next(), lines.next()) {
        (Some(line), None) => serde_json::from_str::<Answer>(line).ok(),
        _ => None,
    };
    if let Some(answer) = answer.filter(|answer| answer.tried == expected) {
        launch.finished = code == Some(0) && exited == 1 && refusals == 0 && !strange;
        launch.escaped = answer.escaped;
    }
    launch
}

fn noted(event: &Value) -> Warning {
    let args = event["args"].as_object().into_iter().flatten();
    let args = args.filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())));
    client::warning(Note {
        code: event["code"].as_str().unwrap_or_default().to_string(),
        args: args.collect(),
    })
}

/// Creating counts only if the file is on the host; an unfinished answer claims nothing.
fn judge(launch: &mut Launch, creates: &[(String, PathBuf)]) {
    if !launch.finished {
        launch.escaped.clear();
    }
    launch.escaped.retain(|name| !name.starts_with("create "));
    let made = creates
        .iter()
        .filter(|(_, path)| path.symlink_metadata().is_ok());
    launch.escaped.extend(made.map(|(name, _)| name.clone()));
}

#[cfg(test)]
mod tests;
