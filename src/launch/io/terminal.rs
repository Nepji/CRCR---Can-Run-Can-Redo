//! The user's terminal and the pseudo-terminal that a program gets in its place (ADR 3.5).
use super::{HELD, Way, refused};
use crate::error::Result;
use crate::policy::forbidden::io_failed;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, SpecialCodeIndex, Termios, isatty, tcgetattr,
    tcgetpgrp, tcgetwinsize, tcsetattr, tcsetwinsize,
};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::rc::Rc;

pub(super) struct Terminal {
    /// The user's terminals; `keys` only if descriptor 0 is one.
    keys: Option<Rc<OwnedFd>>,
    screen: Rc<OwnedFd>,
    other_end: Rc<OwnedFd>,
    pub(super) input: Option<Way>,
    pub(super) output: Way,
    /// End keys that the program's terminal has not taken yet.
    pub(super) ending: usize,
    /// Descriptor 1 is one too; else others may print to `screen` and need whole lines.
    alone: bool,
    foreground: bool,
    /// The settings to go back to, while raw ones are in force.
    kept: Option<Termios>,
}

impl Terminal {
    /// Also returns the program's end. One of `from` must be a terminal.
    pub(super) fn open(from: [BorrowedFd<'_>; 3]) -> Result<(Terminal, OwnedFd)> {
        // Again, as O_NONBLOCK on the given descriptor would also change the user's shell.
        let again = |place: usize| {
            let path = format!("/proc/self/fd/{}", from[place].as_raw_fd());
            let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = rustix::fs::open(path, flags, Mode::empty());
            file.map(Rc::new).map_err(|error| refused(place, error))
        };
        let place = [1, 2, 0].into_iter().find(|&place| isatty(from[place]));
        let screen = again(place.unwrap_or(0))?;
        let keys = isatty(from[0]).then(|| again(0)).transpose()?;
        let (other_end, theirs) = pair(&screen).map_err(ptmx)?;
        let other_end = Rc::new(other_end);
        let terminal = Terminal {
            input: keys.clone().map(|keys| Way::new(keys, other_end.clone())),
            output: Way::new(other_end.clone(), screen.clone()),
            ending: 0,
            alone: isatty(from[1]),
            keys,
            screen,
            other_end,
            foreground: false,
            kept: None,
        };
        Ok((terminal, theirs))
    }

    /// A copy for the keeper.
    pub(super) fn other_end(&self) -> Result<OwnedFd> {
        rustix::io::fcntl_dupfd_cloexec(&self.other_end, 3).map_err(ptmx)
    }

    pub(super) fn enter(&mut self) {
        let Some(keys) = &self.keys else { return };
        let own = rustix::process::getpgrp();
        self.foreground = tcgetpgrp(keys).is_ok_and(|group| group == own);
        if !self.foreground {
            // Whoever took the terminal over has set it for itself.
            self.kept = None;
            return;
        }
        let Ok(now) = tcgetattr(keys) else { return };
        let mut raw = now.clone();
        raw.make_raw();
        raw.local_modes |= now.local_modes & LocalModes::ISIG;
        if !self.alone {
            raw.output_modes = now.output_modes;
        }
        if tcsetattr(keys, OptionalActions::Now, &raw).is_ok() {
            self.kept.get_or_insert(now);
        }
    }

    pub(super) fn leave(&mut self) {
        if let (Some(keys), Some(kept)) = (&self.keys, self.kept.take()) {
            // It fails only if the terminal is gone.
            let _ = tcsetattr(keys, OptionalActions::Now, &kept);
        }
    }

    pub(super) fn is_raw(&self) -> bool {
        self.kept.is_some()
    }

    /// Copies the size of the user's terminal; false if it is the same.
    pub(super) fn resize(&self) -> bool {
        let Ok(size) = tcgetwinsize(&self.screen) else {
            return false;
        };
        tcgetwinsize(&self.other_end).is_ok_and(|old| old != size)
            && tcsetwinsize(&self.other_end, size).is_ok()
    }

    pub(super) fn watch<'a>(&'a self, read: bool, fds: &mut Vec<PollFd<'a>>) {
        if let Some(input) = &self.input {
            input.watch(self.foreground, fds);
        }
        if self.ending > 0 {
            fds.push(PollFd::new(&self.other_end, PollFlags::OUT));
        }
        self.output.watch(read, fds);
    }

    /// `left`: how much output may still be read; None is no limit.
    pub(super) fn step(&mut self, left: &mut Option<usize>) {
        if *left != Some(0) {
            let read = self.output.read(left.unwrap_or(HELD));
            if let (Some(left), Some(n)) = (left, read) {
                // Nothing there now: all from before the end has been copied.
                *left = if n == 0 { 0 } else { *left - n };
            }
        }
        self.output.write();
        if hung_up(&self.other_end) {
            self.input = None;
            self.ending = 0;
        }
        let input = self.input.as_mut();
        if input.is_some_and(|input| !input.step(self.foreground)) {
            self.input = None;
            self.ending = 2;
        }
        if self.ending > 0 && end_input(self.other_end.as_fd(), &mut self.ending) {
            self.ending = 0;
        }
    }
}

fn ptmx(error: Errno) -> crate::error::Error {
    io_failed(Path::new("/dev/ptmx"), error)
}

/// A new pseudo-terminal like `model`: the client's end, which never waits, and the program's.
fn pair(model: &OwnedFd) -> std::result::Result<(OwnedFd, OwnedFd), Errno> {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let ours = openpt(flags)?;
    unlockpt(&ours)?;
    let theirs = ioctl_tiocgptpeer(&ours, flags)?;
    rustix::io::ioctl_fionbio(&ours, true)?;
    tcsetattr(&theirs, OptionalActions::Now, &tcgetattr(model)?)?;
    tcsetwinsize(&theirs, tcgetwinsize(model)?)?;
    Ok((ours, theirs))
}

/// Nobody holds the program's end any more.
fn hung_up(other_end: &OwnedFd) -> bool {
    let mut fds = [PollFd::new(other_end, PollFlags::empty())];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&now)).is_ok() && fds[0].revents().contains(PollFlags::HUP)
}

/// For the keeper too: output goes on, and a program that reads lines sees the end. Never waits.
/// `missing` starts as 2. False: the program's queue is full; call again with the same `missing`
/// when `other_end` is writable, until it is true or nobody holds the program's end.
pub fn end_input(other_end: BorrowedFd<'_>, missing: &mut usize) -> bool {
    let Ok(mut settings) = tcgetattr(other_end) else {
        return true;
    };
    if settings.input_modes.contains(InputModes::IXON) {
        // Else output that Ctrl+S has stopped stays stopped for ever; a key could not get through.
        settings.input_modes.remove(InputModes::IXON);
        let _ = tcsetattr(other_end, OptionalActions::Now, &settings);
    }
    let key = settings.special_codes[SpecialCodeIndex::VEOF];
    // 0 is a key that the program has switched off.
    if key == 0 || !settings.local_modes.contains(LocalModes::ICANON) {
        return true;
    }
    // Twice: the first may only finish a half line.
    match rustix::io::write(other_end, &vec![key; *missing]) {
        Ok(n) => *missing -= n,
        Err(Errno::AGAIN | Errno::INTR) => {}
        Err(_) => return true,
    }
    *missing == 0
}

/// Reads once and throws it away; false: nobody can write any more.
pub fn discard(other_end: BorrowedFd<'_>) -> bool {
    match rustix::io::read(other_end, &mut [0; HELD]) {
        Ok(n) => n > 0,
        Err(error) => matches!(error, Errno::AGAIN | Errno::INTR),
    }
}
