//! Descriptors 0-2 of a program: checks, copying, pseudo-terminal (ADR 3.5).
use crate::error::{Error, Result};
use crate::policy::forbidden::io_failed;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{FileType, OFlags};
use rustix::io::Errno;
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::termios::{isatty, tcgetattr};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::Path;
use std::rc::Rc;

mod terminal;
use terminal::Terminal;
#[allow(unused_imports)] // until 0018b2
pub use terminal::{discard, end_input};

const HELD: usize = 16 * 1024;
/// More than the kernel holds of a program's output.
const LAST: usize = 64 * 1024;

/// What goes to the keeper; the client closes it right after sending. An open copy here would hide
/// the end of the output.
pub struct Given {
    pub files: [OwnedFd; 3],
    pub other_end: Option<OwnedFd>,
}

pub struct Io {
    /// A regular file as input, on its way into a pipe.
    file: Option<Way>,
    terminal: Option<Terminal>,
    started: bool,
    /// After `ended`: how much output may still follow.
    left: Option<usize>,
}

struct Way {
    /// None: nothing more comes.
    from: Option<Rc<OwnedFd>>,
    /// None: what comes is thrown away.
    to: Option<Rc<OwnedFd>>,
    held: Vec<u8>,
}

impl Way {
    fn new(from: Rc<OwnedFd>, to: Rc<OwnedFd>) -> Way {
        Way {
            from: Some(from),
            to: Some(to),
            held: Vec::new(),
        }
    }

    /// `read` is false while the source must be left alone.
    fn watch<'a>(&'a self, read: bool, fds: &mut Vec<PollFd<'a>>) {
        let (file, wanted) = if !self.held.is_empty() {
            (&self.to, PollFlags::OUT)
        } else if read {
            (&self.from, PollFlags::IN)
        } else {
            return;
        };
        fds.extend(file.as_ref().map(|file| PollFd::new(file, wanted)));
    }

    /// One read, unless something is held. Some(0): there is nothing, now or for ever.
    fn read(&mut self, most: usize) -> Option<usize> {
        let from = self.from.as_ref().filter(|_| self.held.is_empty())?;
        let mut bytes = [0; HELD];
        match rustix::io::read(from, &mut bytes[..most.min(HELD)]) {
            Err(Errno::INTR) => None,
            Err(Errno::AGAIN) => Some(0),
            Ok(0) | Err(_) => {
                self.from = None;
                Some(0)
            }
            Ok(n) => {
                self.held.extend(&bytes[..n]);
                Some(n)
            }
        }
    }

    fn write(&mut self) {
        if self.held.is_empty() {
            return;
        }
        match self.to.as_ref().map(|to| rustix::io::write(to, &self.held)) {
            Some(Ok(n)) => drop(self.held.drain(..n)),
            Some(Err(Errno::AGAIN | Errno::INTR)) => {}
            Some(Err(_)) | None => {
                self.to = None;
                self.held.clear();
            }
        }
    }

    /// False: one side is gone.
    fn step(&mut self, read: bool) -> bool {
        if read {
            self.read(HELD);
        }
        self.write();
        self.from.is_some() && self.to.is_some()
    }
}

/// Refuses what would lead a program out of its sandbox; both ways were shown.
fn check(place: usize, file: BorrowedFd<'_>) -> Result<FileType> {
    let failed = |error: Errno| refused(place, error);
    // First, as a folder may be opened like this too.
    if rustix::fs::fcntl_getfl(file)
        .map_err(failed)?
        .contains(OFlags::PATH)
    {
        return Err(refused(place, "it is not open for reading or writing"));
    }
    let stat = rustix::fs::fstat(file).map_err(failed)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind == FileType::Directory {
        return Err(refused(place, "a folder cannot be handed to a program"));
    }
    if kind == FileType::CharacterDevice && stat.st_rdev == rustix::fs::makedev(5, 2) {
        return Err(refused(place, "it controls a terminal"));
    }
    if kind == FileType::CharacterDevice && tcgetattr(file).err() == Some(Errno::IO) {
        // A terminal that has hung up; the program would get it as it is.
        return Err(failed(Errno::IO));
    }
    Ok(kind)
}

fn refused(place: usize, reason: impl ToString) -> Error {
    io_failed(Path::new(&format!("/dev/fd/{place}")), reason)
}

/// Changes nothing on the user's terminal and reads nothing yet.
pub fn prepare(from: [BorrowedFd<'_>; 3]) -> Result<(Given, Io)> {
    let input = check(0, from[0])?;
    check(1, from[1])?;
    check(2, from[2])?;
    let (mut terminal, mut theirs) = (None, None);
    if from.iter().any(isatty) {
        let (open, end) = Terminal::open(from)?;
        (terminal, theirs) = (Some(open), Some(end));
    }
    let mut file = None;
    let mut give = |place: usize| -> std::result::Result<OwnedFd, Errno> {
        let given = from[place];
        if let Some(theirs) = theirs.as_ref().filter(|_| isatty(given)) {
            return rustix::io::fcntl_dupfd_cloexec(theirs, 3);
        }
        let copy = rustix::io::fcntl_dupfd_cloexec(given, 3)?;
        if place != 0 || input != FileType::RegularFile {
            return Ok(copy);
        }
        let (reader, writer) = pipe_with(PipeFlags::CLOEXEC)?;
        rustix::io::ioctl_fionbio(&writer, true)?;
        file = Some(Way::new(Rc::new(copy), Rc::new(writer)));
        Ok(reader)
    };
    let mut give = |place| give(place).map_err(|error| refused(place, error));
    let files = [give(0)?, give(1)?, give(2)?];
    let other_end = terminal.as_ref().map(Terminal::other_end).transpose()?;
    let io = Io {
        file,
        terminal,
        started: false,
        left: None,
    };
    Ok((Given { files, other_end }, io))
}

impl Io {
    /// After `started`: raw settings, input is read from now on.
    pub fn enter(&mut self) {
        self.started = true;
        if let Some(terminal) = &mut self.terminal {
            terminal.enter();
        }
    }

    /// The settings are back; harmless twice.
    pub fn leave(&mut self) {
        if let Some(terminal) = &mut self.terminal {
            terminal.leave();
        }
    }

    /// What the program shall get.
    pub fn signal(&mut self, signal: i32) -> Option<i32> {
        match signal {
            libc::SIGTTOU => return None,
            libc::SIGTSTP => {
                self.leave();
                // Not SIGSTOP: where nobody could continue this process, the kernel ignores this one.
                sys::raise(libc::SIGTTIN);
                // No SIGCONT follows a stop that was ignored.
                if self.started {
                    self.enter();
                }
                return None;
            }
            libc::SIGCONT if self.started => self.enter(),
            libc::SIGCONT | libc::SIGWINCH => {}
            other => return Some(other),
        }
        // The pseudo-terminal controls nobody, so the kernel tells no program.
        let resized = self.terminal.as_ref().is_some_and(Terminal::resize);
        resized.then_some(libc::SIGWINCH)
    }

    pub fn watch<'a>(&'a self, fds: &mut Vec<PollFd<'a>>) {
        if let Some(file) = &self.file {
            file.watch(true, fds);
        }
        if let Some(terminal) = &self.terminal {
            terminal.watch(self.left != Some(0), fds);
        }
    }

    /// At most one read and one write each way; never waits.
    pub fn step(&mut self) {
        self.file.take_if(|file| !file.step(true));
        if let Some(terminal) = &mut self.terminal {
            terminal.step(&mut self.left);
        }
    }

    /// `exited` came: input stops, the rest of the output follows.
    pub fn ended(&mut self) {
        self.file = None;
        self.left = Some(LAST);
        if let Some(terminal) = &mut self.terminal {
            terminal.input = None;
            terminal.ending = 0;
        }
    }

    pub fn done(&self) -> bool {
        self.left.is_some_and(|left| {
            let output = self.terminal.as_ref().map(|terminal| &terminal.output);
            output.is_none_or(|way| way.held.is_empty() && (left == 0 || way.from.is_none()))
        })
    }

    /// A line of crcr itself, with the old settings.
    pub fn beside<T>(&mut self, print: impl FnOnce() -> T) -> T {
        let raw = self.terminal.as_ref().is_some_and(Terminal::is_raw);
        self.leave();
        let printed = print();
        if raw {
            self.enter();
        }
        printed
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.leave();
    }
}

#[cfg(test)]
mod tests;
