use crate::cli::out::Out;
use crate::cli::tag::edit::{decoded, lock, named, refused};
use crate::error::{Error, Kind, Result};
use crate::launch::keeper::{client, poll_until, wait_gone};
use crate::launch::protocol::{FromClient, FromKeeper, MAX_PACKET, receive, send};
use crate::names::encode_path;
use crate::policy::forbidden::io_failed;
use crate::policy::unit;
use crate::store::grants;
use rustix::event::{PollFd, PollFlags};
use serde_json::json;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::time::{Duration, Instant};

/// 20 s for the root's lock, 14 s for the end, and a reserve.
const LIMIT: Duration = Duration::from_secs(45);

pub fn run(folder: &Path, all: bool, now: bool, out: &mut Out) -> Result<u8> {
    let (root, shown, dir, unit) = match named(folder) {
        Ok((name, Some(root))) => {
            // An unreadable `access.toml` must not keep programs alive.
            let grants = grants::load().unwrap_or_default();
            let unit = unit::unit(&root, &name, &grants);
            let unit = if all { None } else { Some(unit?.id) };
            let shown = if all { root.path.clone() } else { name };
            (root.path, shown, root.dir, unit)
        }
        Ok((_, None)) => return Err(refused("not_in_sandbox", vec![])),
        Err(error) if all && matches!(error.code, "tags_missing" | "tags_invalid") => {
            let root = error.args.iter().find(|(place, _)| *place == "root");
            let root = decoded(root.map(|(_, root)| root).ok_or_else(|| error.clone())?);
            let dir = File::open(&root).map_err(|error| io_failed(&root, error))?;
            (root.clone(), root, dir.into(), None)
        }
        Err(error) => return Err(error),
    };
    let (runtime, lock) = lock(dir.as_fd())?;
    let units = unit.map_or_else(|| units(runtime.as_fd()), |unit| Ok(vec![unit]))?;
    let mut keepers = Vec::new();
    let mut failed = None;
    for unit in units {
        // One that does not answer must not save the others.
        let found = client::find(runtime.as_fd(), &unit, &root);
        match found.and_then(|keeper| or_gone(keeper, runtime.as_fd(), &unit)) {
            Ok(keeper) => keepers.extend(keeper),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    // The keepers need it to end.
    drop(lock);
    let shown = vec![("folder", encode_path(&shown))];
    let grace_ms = if now { 0 } else { 5000 };
    for keeper in &keepers {
        // One that is gone shows itself below.
        let _ = send(keeper.as_fd(), &FromClient::Stop { grace_ms }, &[]);
    }
    let until = Instant::now() + LIMIT;
    for keeper in &keepers {
        if let Err(error) = stopped(keeper, until) {
            let error = error.unwrap_or_else(|| {
                let mut args = shown.clone();
                args.push(("what", "keeper".into()));
                Error::new(Kind::Failed, "stop_failed", args)
            });
            failed = failed.or(Some(error));
        }
    }
    if let Some(error) = failed {
        return Err(error);
    }
    let code = if keepers.is_empty() {
        "stop_nothing"
    } else {
        "stop_done"
    };
    out.line(code, &shown);
    out.result("stop", json!({}));
    Ok(0)
}

/// Without a keeper, what a killed one has left must have ended too.
fn or_gone(
    keeper: Option<OwnedFd>,
    runtime: BorrowedFd<'_>,
    unit: &str,
) -> Result<Option<OwnedFd>> {
    if keeper.is_none() {
        wait_gone(runtime, Some(unit))?;
    }
    Ok(keeper)
}

/// Every unit with a keeper, or with what a killed one has left.
pub(crate) fn units(runtime: BorrowedFd<'_>) -> Result<Vec<String>> {
    let here = format!("/proc/self/fd/{}", runtime.as_raw_fd());
    let failed = |error| io_failed(Path::new(&here), error);
    let mut units = Vec::new();
    for entry in std::fs::read_dir(&here).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if entry.path().join("keeper.sock").symlink_metadata().is_ok() {
            units.extend(entry.file_name().into_string());
        }
    }
    Ok(units)
}

/// Err: the keeper's own answer, or None if it gave none.
fn stopped(keeper: &OwnedFd, until: Instant) -> std::result::Result<(), Option<Error>> {
    loop {
        let mut fds = [PollFd::new(keeper, PollFlags::IN)];
        if !matches!(poll_until(&mut fds, until), Ok(1..)) {
            return Err(None);
        }
        match receive::<FromKeeper>(keeper.as_fd(), MAX_PACKET) {
            Ok(Some((FromKeeper::Stopped {}, _))) => return Ok(()),
            Ok(Some((FromKeeper::Refused { note, .. }, _))) => {
                return Err(Some(client::told(note)));
            }
            Ok(Some(_)) => {}
            _ => return Err(None),
        }
    }
}

#[cfg(test)]
mod tests;
