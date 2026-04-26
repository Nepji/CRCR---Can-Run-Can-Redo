//! Pid 1 of the sandbox: found once, recorded for later starts. It can outlive its keeper by some
//! milliseconds and still writes until then.
use crate::error::{Error, Kind, Result};
use crate::policy::forbidden::io_failed;
use crate::store::atomic;
use rustix::fs::{Mode, OFlags, openat};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) const RECORD: &str = "pid1";
const WAIT: Duration = Duration::from_secs(3);

pub(super) struct First {
    pub pidfd: OwnedFd,
    pub pid: i32,
    pub start: u64,
}

/// A process with this parent, which the caller holds: its pidfd and its status.
pub(super) fn child_of(pid: i32, parent: Pid) -> std::result::Result<(OwnedFd, String), String> {
    let pidfd = Pid::from_raw(pid)
        .ok_or(Errno::SRCH)
        .and_then(|pid| pidfd_open(pid, PidfdFlags::empty()))
        .map_err(|error| error.to_string())?;
    // Read after the pidfd: a reused number would have another parent.
    let path = format!("/proc/{pid}/status");
    let status = std::fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?;
    if last(&status, "PPid:") != Some(parent.as_raw_pid()) {
        return Err(format!("process {pid} has another parent"));
    }
    Ok((pidfd, status))
}

/// The last number of a line of `/proc/PID/status`.
fn last(status: &str, name: &str) -> Option<i32> {
    let line = status.lines().find_map(|line| line.strip_prefix(name))?;
    line.split_ascii_whitespace().last()?.parse().ok()
}

/// The only child of `bwrap`, which the caller has not reaped yet or holds by a pidfd.
pub(super) fn first(bwrap: Pid) -> Result<First> {
    let failed = |cause: String| {
        let args = vec![("part", "process 1".to_string())];
        Error::new(Kind::Failed, "build_failed", args).because(cause)
    };
    let parent = bwrap.as_raw_pid();
    let path = format!("/proc/{parent}/task/{parent}/children");
    let children = std::fs::read_to_string(&path);
    let children = children.map_err(|error| failed(format!("{path}: {error}")))?;
    let mut numbers = children.split_ascii_whitespace().map(str::parse::<i32>);
    let (Some(Ok(pid)), None) = (numbers.next(), numbers.next()) else {
        return Err(failed(format!("children of bwrap: '{children}'")));
    };
    let (pidfd, status) = child_of(pid, bwrap).map_err(failed)?;
    if last(&status, "NSpid:") != Some(1) {
        return Err(failed(format!("process {pid} is not pid 1")));
    }
    let stat = std::fs::read(format!("/proc/{pid}/stat")).map_err(|e| failed(e.to_string()))?;
    let start = start_time(&stat).ok_or_else(|| failed("unknown form of stat".into()))?;
    Ok(First { pidfd, pid, start })
}

/// Field 22 of `/proc/PID/stat`; the name in field 2 can hold spaces and brackets.
fn start_time(stat: &[u8]) -> Option<u64> {
    let end = stat.iter().rposition(|byte| *byte == b')')?;
    let rest = std::str::from_utf8(&stat[end + 1..]).ok()?;
    rest.split_ascii_whitespace().nth(19)?.parse().ok()
}

pub(super) fn record(dir: BorrowedFd<'_>, first: &First) -> Result<()> {
    let text = format!("{} {}\n", first.pid, first.start);
    atomic::write(dir, RECORD, text.as_bytes())
}

/// Waits until the recorded process is gone: of one unit, or (None) of every unit folder.
/// 3 s in all, then `busy`.
pub(crate) fn wait_gone(runtime: BorrowedFd<'_>, unit: Option<&str>) -> Result<()> {
    wait_within(runtime, unit, WAIT)
}

fn wait_within(runtime: BorrowedFd<'_>, unit: Option<&str>, limit: Duration) -> Result<()> {
    let here = PathBuf::from(format!("/proc/self/fd/{}", runtime.as_raw_fd()));
    let shown = std::fs::read_link(&here).unwrap_or_default();
    let mut units = Vec::new();
    if let Some(unit) = unit {
        units.push(PathBuf::from(unit));
    } else {
        for entry in here.read_dir().map_err(|error| io_failed(&shown, error))? {
            let entry = entry.map_err(|error| io_failed(&shown, error))?;
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                units.push(entry.file_name().into());
            }
        }
    }
    let until = Instant::now() + limit;
    for unit in units {
        let name = unit.join(RECORD);
        let failed = |reason: String| io_failed(&shown.join(&name), reason);
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = match openat(runtime, &name, flags, Mode::empty()) {
            Ok(file) => File::from(file),
            Err(Errno::NOENT) => continue,
            Err(error) => return Err(failed(error.to_string())),
        };
        let mut text = String::new();
        let read = file.take(64).read_to_string(&mut text);
        read.map_err(|error| failed(error.to_string()))?;
        let (pid, start) = recorded(&text).ok_or_else(|| failed("it is damaged".into()))?;
        while alive(pid, start) {
            if Instant::now() >= until {
                return Err(Error::new(Kind::Refused, "busy", vec![]));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

/// `PID START\n` and no other spelling.
fn recorded(text: &str) -> Option<(i32, u64)> {
    let (pid, start) = text.strip_suffix('\n')?.split_once(' ')?;
    let (pid, start) = (pid.parse().ok()?, start.parse().ok()?);
    (pid > 0 && format!("{pid} {start}\n") == text).then_some((pid, start))
}

/// Anything unclear counts as alive.
fn alive(pid: i32, start: u64) -> bool {
    match std::fs::read(format!("/proc/{pid}/stat")) {
        Ok(stat) => start_time(&stat).is_none_or(|now| now == start),
        Err(error) => {
            error.kind() != ErrorKind::NotFound
                && error.raw_os_error() != Some(Errno::SRCH.raw_os_error())
        }
    }
}

#[cfg(test)]
mod tests;
