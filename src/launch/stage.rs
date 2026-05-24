//! ADR 3.8: takes `setup` from the keeper and becomes `bwrap`.
use super::protocol::{FromStage, MAX_MESSAGE, StagePart, ToStage, receive, send};
use super::tools;
use crate::error::{Error, Kind, Result};
use crate::names;
use crate::sys;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{AtFlags, CWD, MemfdFlags, Mode, OFlags, memfd_create, openat, unlinkat};
use rustix::io::{Errno, FdFlags, fcntl_setfd, retry_on_intr};
use rustix::net::{
    AddressFamily, SocketAddrUnix, SocketFlags, SocketType, accept_with, bind, listen, socket_with,
};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub(super) const SOCKET: &str = "stage.sock";
const LIMIT: Timespec = Timespec {
    tv_sec: 5,
    tv_nsec: 0,
};
/// Shorter than the keeper's limit for the stage, so that its text arrives.
const RULES: Duration = Duration::from_secs(3);
/// Of what `nft` says.
const SAID: usize = 4096;

/// `crcr __stage DIR`.
pub fn main(dir: &Path) -> Result<u8> {
    raise_open_files().map_err(failed)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = openat(CWD, dir, flags, Mode::empty()).map_err(failed)?;
    let control = connection(dir.as_fd())?;
    wait(control.as_fd())?;
    let Some((ToStage::Setup { nft, tools, args }, files)) =
        receive::<ToStage>(control.as_fd(), MAX_MESSAGE)?
    else {
        return Ok(0);
    };
    let answer = |part, cause: std::io::Error| {
        let failed = FromStage::StageFailed {
            part,
            errno: cause.raw_os_error().unwrap_or(0),
            stderr: cause.to_string(),
        };
        send(control.as_fd(), &failed, &[]).map(|()| 125)
    };
    // Before anything else: `bwrap` never starts in a network without rules.
    if let Err(cause) = load(nft.as_deref(), tools.nft.as_deref()) {
        return answer(StagePart::Nft, cause);
    }
    let numbers: Vec<i32> = files.iter().map(AsRawFd::as_raw_fd).collect();
    let Some(options) = fill(&args, &numbers) else {
        return answer(StagePart::Exec, std::io::ErrorKind::InvalidInput.into());
    };
    let options = match options_file(&options, &files, control.as_fd()) {
        Ok(options) => options,
        Err(cause) => return answer(StagePart::Exec, cause),
    };
    let Some(bwrap) = names::decode(&tools.bwrap) else {
        return answer(StagePart::Exec, std::io::ErrorKind::InvalidInput.into());
    };
    send(control.as_fd(), &FromStage::StageReady {}, &[])?;
    let cause = Command::new(OsStr::from_bytes(&bwrap))
        .args(["--args", &options.as_raw_fd().to_string()])
        .args(["--", "/run/crcr", "__inside"])
        .arg(control.as_raw_fd().to_string())
        .exec();
    answer(StagePart::Exec, cause)
}

/// Rules without `nft`, or `nft` without rules, is a mistake of the keeper.
fn load(rules: Option<&str>, nft: Option<&str>) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let (rules, nft) = match (rules, nft) {
        (None, None) => return Ok(()),
        (Some(rules), Some(nft)) => (rules, names::decode(nft).ok_or_else(invalid)?),
        _ => return Err(invalid()),
    };
    let mut file = File::from(memfd_create("rules", MemfdFlags::CLOEXEC)?);
    file.write_all(rules.as_bytes())?;
    file.rewind()?;
    let nft = Path::new(OsStr::from_bytes(&nft));
    let done = tools::ask_with(nft, &["-f", "-"], file.into(), RULES)
        .map_err(|error| io::Error::other(error.detail.unwrap_or_default()))?;
    if done.status.success() {
        return Ok(());
    }
    let said = &done.stderr[..done.stderr.len().min(SAID)];
    let said = String::from_utf8_lossy(said);
    Err(io::Error::other(format!("{}: {said}", done.status)))
}

fn failed(cause: impl ToString) -> Error {
    let args = vec![("part", "stage".to_string())];
    Error::new(Kind::Failed, "build_failed", args).because(cause)
}

/// Several hundred descriptors may arrive.
pub(super) fn raise_open_files() -> rustix::io::Result<()> {
    let maximum = getrlimit(Resource::Nofile).maximum;
    let current = maximum;
    setrlimit(Resource::Nofile, Rlimit { current, maximum })
}

fn wait(on: BorrowedFd<'_>) -> Result<()> {
    let mut fds = [PollFd::from_borrowed_fd(on, PollFlags::IN)];
    match retry_on_intr(|| poll(&mut fds, Some(&LIMIT))).map_err(failed)? {
        0 => Err(failed(Errno::TIMEDOUT)),
        _ => Ok(()),
    }
}

/// The address of a socket in `dir`, short whatever the path of the folder is.
pub(super) fn address(dir: BorrowedFd<'_>, name: &str) -> rustix::io::Result<SocketAddrUnix> {
    SocketAddrUnix::new(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd()))
}

/// One connection of this user; the socket's name is gone afterwards, however it ends.
fn connection(dir: BorrowedFd<'_>) -> Result<OwnedFd> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let listener =
        socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, flags, None).map_err(failed)?;
    let at = address(dir, SOCKET).map_err(failed)?;
    bind(&listener, &at).map_err(failed)?;
    let taken = listen(&listener, 1)
        .map_err(failed)
        .and_then(|()| wait(listener.as_fd()))
        .and_then(|()| accept_with(&listener, SocketFlags::CLOEXEC).map_err(failed));
    unlinkat(dir, SOCKET, AtFlags::empty()).map_err(failed)?;
    let control = taken?;
    let peer = sys::peer_uid(control.as_fd()).map_err(failed)?;
    if peer != rustix::process::geteuid().as_raw() {
        return Err(failed(Errno::PERM));
    }
    Ok(control)
}

/// A whole `@N` is a descriptor, also as `/proc/self/fd/@N`; everything else is `%XX` text.
/// None: a bad number or bad text.
fn fill(args: &[String], files: &[i32]) -> Option<Vec<Vec<u8>>> {
    const LINK: &str = "/proc/self/fd/";
    let one = |arg: &String| {
        let link = arg.strip_prefix(LINK).filter(|rest| rest.starts_with('@'));
        let (before, rest) = link.map_or(("", arg.as_str()), |rest| (LINK, rest));
        match rest.strip_prefix('@') {
            Some(number) => {
                let index: usize = number.parse().ok()?;
                let file = files.get(index)?;
                (index.to_string() == number).then(|| format!("{before}{file}").into_bytes())
            }
            None => names::decode(arg),
        }
    };
    args.iter().map(one).collect()
}

/// The options for `--args`; `files`, it and `control` stay open for `bwrap`.
fn options_file(
    options: &[Vec<u8>],
    files: &[OwnedFd],
    control: BorrowedFd<'_>,
) -> std::io::Result<File> {
    let mut file = File::from(memfd_create("options", MemfdFlags::CLOEXEC)?);
    for option in options {
        file.write_all(option)?;
        file.write_all(&[0])?;
    }
    file.rewind()?;
    for fd in files.iter().map(AsFd::as_fd).chain([file.as_fd(), control]) {
        fcntl_setfd(fd, FdFlags::empty())?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests;
