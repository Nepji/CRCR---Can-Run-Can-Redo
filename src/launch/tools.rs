use super::keeper::poll_until;
use crate::error::{Error, Kind, Result};
use crate::names::show;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{OFlags, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const KILLED: Duration = Duration::from_secs(1);

/// ADR 2.1, "Host tools"; None if missing or not trusted.
pub fn find(name: &str) -> Option<PathBuf> {
    find_in(&["/usr/bin", "/usr/sbin", "/bin", "/sbin"], name, 0)
}
/// Follows links: what counts is the file that would run.
fn find_in(folders: &[impl AsRef<Path>], name: &str, owner: u32) -> Option<PathBuf> {
    let mut paths = folders.iter().map(|folder| folder.as_ref().join(name));
    paths.find(|path| {
        std::fs::metadata(path).is_ok_and(|file| {
            file.is_file()
                && file.uid() == owner
                && file.mode() & 0o022 == 0
                && file.mode() & 0o111 != 0
        })
    })
}
/// Runs a tool and kills it after `limit`.
// shortcut: a tool that prints more than a pipe holds (64 KiB) counts as hanging, read while waiting when a tool needs it
pub fn ask(tool: &Path, args: &[&str], limit: Duration) -> Result<Output> {
    ask_with(tool, args, Stdio::null(), limit)
}
pub fn ask_with(tool: &Path, args: &[&str], input: Stdio, limit: Duration) -> Result<Output> {
    let mut command = Command::new(tool);
    command.args(args).env_clear().current_dir("/").stdin(input);
    answer(command, limit)
}

/// The same for a command made by the caller; what it prints is collected.
pub fn answer(mut command: Command, limit: Duration) -> Result<Output> {
    let tool = show(command.get_program().as_bytes());
    let failed = |cause: io::Error| {
        let part = tool.clone();
        Error::new(Kind::Failed, "build_failed", vec![("part", part)]).because(cause)
    };
    let late = || failed(Errno::TIMEDOUT.into());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let until = Instant::now() + limit;
    let mut child = sys::spawn(&mut command, &[]).map_err(failed)?;
    let pidfd = match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
        Ok(pidfd) => pidfd,
        Err(error) => {
            // Best effort: the first error is the one to report.
            let _ = sys::signal_group(child.id(), libc::SIGKILL);
            let _ = child.wait();
            return Err(failed(error.into()));
        }
    };
    let mut fds = [PollFd::new(&pidfd, PollFlags::IN)];
    let waited = poll_until(&mut fds, until);
    // Always, before reaping: a tool may leave children. What fails here shows below.
    let _ = sys::signal_group(child.id(), libc::SIGKILL);
    // A process in uninterruptible sleep must not hold up the caller.
    if poll_until(&mut fds, Instant::now() + KILLED) != Ok(1) {
        return Err(late());
    }
    let status = child.wait().map_err(failed)?;
    if waited.map_err(|error| failed(error.into()))? == 0 {
        return Err(late());
    }
    Ok(Output {
        status,
        stdout: printed(child.stdout.take()).map_err(failed)?,
        stderr: printed(child.stderr.take()).map_err(failed)?,
    })
}
/// What is in the pipe now: a child that left the group may still hold it.
fn printed(pipe: Option<impl Read + AsFd>) -> io::Result<Vec<u8>> {
    let mut bytes = vec![];
    if let Some(pipe) = pipe {
        fcntl_setfl(&pipe, OFlags::NONBLOCK)?;
        // The limit: such a child may also go on writing.
        match pipe.take(1 << 16).read_to_end(&mut bytes) {
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
            _ => {}
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
