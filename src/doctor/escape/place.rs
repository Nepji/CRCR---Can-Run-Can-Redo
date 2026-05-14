//! What a run makes on the host, and its removal.
use super::{ENDING, STOP, cause, failed};
use crate::error::Result;
use crate::launch::tools;
use crate::names::show;
use crate::safe_fs;
use crate::store::lock::{self, Hold, Lock};
use rustix::fs::{CWD, Mode, OFlags, mkdirat, openat};
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// What this run makes: one folder in the home, one in `/tmp`, one runtime folder.
/// shortcut: SIGKILL leaves them; the next run names the one in the home.
pub(super) struct Place {
    binary: PathBuf,
    pub(super) name: String,
    home: OwnedFd,
    tmp: OwnedFd,
    pub(super) base: PathBuf,
    pub(super) temporary: Option<PathBuf>,
    /// The folder, and whether this run made it. None: nothing was started.
    pub(super) runtime: Option<(PathBuf, bool)>,
    /// Tried once, also if nothing could be deleted: the line has said so.
    done: bool,
}

pub(super) fn folder(path: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    Ok(openat(CWD, path, flags, Mode::empty())?)
}

impl Place {
    /// Both folders must not exist yet.
    pub(super) fn new(binary: PathBuf, home: &Path, tmp: &Path, name: String) -> Result<Place> {
        let mut place = Place {
            binary,
            base: home.join(&name),
            home: folder(home).map_err(failed)?,
            tmp: folder(tmp).map_err(failed)?,
            temporary: None,
            runtime: None,
            done: false,
            name,
        };
        if let Err(error) = mkdirat(&place.home, &place.name, Mode::RWXU) {
            place.done = true;
            return Err(failed(error));
        }
        mkdirat(&place.tmp, &place.name, Mode::RWXU).map_err(failed)?;
        place.temporary = Some(tmp.join(&place.name));
        Ok(place)
    }

    pub(super) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .current_dir(&self.base)
            .stdin(Stdio::null());
        command
    }

    /// Stops the sandbox; deletes only if nothing runs. An error names all that is left.
    pub(super) fn remove(&mut self) -> Result<()> {
        if std::mem::replace(&mut self.done, true) {
            return Ok(());
        }
        // Held while deleting.
        let (held, mut wrong) = match self.stop() {
            Ok(held) => (held, None),
            Err(error) => (None, Some(cause(error))),
        };
        if wrong.is_none() {
            let name: &OsStr = self.name.as_ref();
            let mut all = vec![safe_fs::remove_tree(self.home.as_fd(), name)];
            if self.temporary.is_some() {
                all.push(safe_fs::remove_tree(self.tmp.as_fd(), name));
            }
            if let Some((runtime, true)) = &self.runtime
                && let (Some(parent), Some(name)) = (runtime.parent(), runtime.file_name())
            {
                let parent = folder(parent).map_err(failed);
                all.push(parent.and_then(|parent| safe_fs::remove_tree(parent.as_fd(), name)));
            }
            wrong = all.into_iter().find_map(|done| done.err()).map(cause);
        }
        drop(held);
        let Some(wrong) = wrong else { return Ok(()) };
        let runtime = self.runtime.as_ref().filter(|(_, fresh)| *fresh);
        let paths = [Some(&self.base), self.temporary.as_ref()];
        let left = (paths.into_iter().flatten())
            .chain(runtime.map(|(path, _)| path))
            .filter(|path| path.symlink_metadata().is_ok())
            .map(|path| show(path.as_os_str().as_encoded_bytes()));
        let left = left.collect::<Vec<_>>().join(", ");
        Err(failed(format!("left: {left}: {wrong}")))
    }

    /// The locks of the sandbox, once nothing runs in it.
    fn stop(&self) -> Result<Option<(Lock, Lock)>> {
        let Some((runtime, _)) = &self.runtime else {
            return Ok(None);
        };
        let mut stop = self.command(&["stop", "--all", "--now"]);
        stop.arg(self.base.join("box"));
        // The locks below decide, whatever this says.
        let _ = tools::answer(stop, STOP);
        let dir = folder(runtime).map_err(failed)?;
        let lock = lock::lock(dir.as_fd())?;
        let until = Instant::now() + ENDING;
        loop {
            if let Some(running) = lock::running(dir.as_fd(), Hold::Exclusive)? {
                return Ok(Some((lock, running)));
            }
            if Instant::now() >= until {
                return Err(failed("something is still running"));
            }
            sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // Only after an early end; there is no line of the answer to say it in.
        if let Err(error) = self.remove() {
            let _ = writeln!(io::stderr(), "crcr: {}", show(cause(error).as_bytes()));
        }
    }
}
