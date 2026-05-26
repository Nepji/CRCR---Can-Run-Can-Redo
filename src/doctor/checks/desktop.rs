//! The lines about the desktop: what a launch does not say by itself.
use super::{Check, State, folder, reason, text};
use crate::doctor::escape::cause;
use crate::doctor::fixes::missing;
use crate::launch::{tools, wayland};
use crate::safe_fs;
use crate::store::atomic::random;
use rustix::fs::{Mode, mkdirat};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;

/// What a display said: whether a security context is used, and the globals on its socket.
type Seen = Result<(bool, Result<Vec<String>, String>), NoDisplay>;

#[derive(Debug)]
enum NoDisplay {
    /// A launch warns and starts console programs.
    Absent(String),
    /// Every launch fails.
    Broken(String),
    /// Doctor could not look.
    Unknown(String),
}

/// A private folder for the socket of the security context.
/// shortcut: SIGKILL leaves it in `XDG_RUNTIME_DIR`, which the end of the session empties.
struct Scratch {
    parent: OwnedFd,
    name: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Best effort: an empty folder or a dead socket in the session's folder.
        let _ = safe_fs::remove_tree(self.parent.as_fd(), self.name.as_ref());
    }
}

fn look() -> Seen {
    let (scratch, dir) = scratch().map_err(NoDisplay::Unknown)?;
    let found = wayland::connect(dir.as_fd(), "doctor", false);
    let found = found.map_err(|error| NoDisplay::Broken(cause(error)))?;
    let seen = match found {
        (Some(display), _) => {
            let globals = wayland::offered(&display.socket).map_err(|error| error.to_string());
            Ok((display.context.is_some(), globals))
        }
        (None, Some(none)) => {
            let why = format!("{} {}", none.code, reason(&none));
            Err(NoDisplay::Absent(why.trim_end().into()))
        }
        (None, None) => Err(NoDisplay::Absent("no graphical session".into())),
    };
    drop(scratch);
    seen
}

fn scratch() -> Result<(Scratch, OwnedFd), String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let runtime = runtime.filter(|path| path.is_absolute());
    let runtime = runtime.ok_or("no XDG_RUNTIME_DIR")?;
    let parent = folder(&runtime).map_err(|error| error.to_string())?;
    let name = format!("crcr-doctor-{}", random().map_err(|e| e.to_string())?);
    mkdirat(&parent, &name, Mode::RWXU).map_err(|error| error.to_string())?;
    let scratch = Scratch { parent, name };
    let dir = folder(&runtime.join(&scratch.name)).map_err(|error| error.to_string())?;
    Ok((scratch, dir))
}

/// `wayland`, with a display `context` and `clipboard`, and `xwayland`.
pub fn desktop() -> Vec<Check> {
    windows(look(), tools::find("Xwayland").is_some())
}

fn windows(seen: Seen, xwayland: bool) -> Vec<Check> {
    let display = seen.is_ok();
    let mut all = match seen {
        Err(NoDisplay::Absent(why)) => vec![Check::lost("wayland", "lost_windows").detail(why)],
        Err(NoDisplay::Broken(why)) => vec![Check::new("wayland", State::Blocked).detail(why)],
        Err(NoDisplay::Unknown(why)) => vec![Check::untested("wayland", why)],
        Ok((context, globals)) => {
            let context = match context {
                true => Check::ok("context"),
                false => Check::lost("context", "lost_context"),
            };
            let clipboard = match globals {
                Ok(globals) => clipboard(&globals),
                Err(why) => Check::untested("clipboard", why),
            };
            vec![Check::ok("wayland"), context, clipboard]
        }
    };
    // Found, not started: it would open a window.
    let mut check = match xwayland && display {
        true => Check::ok("xwayland").detail("found, not started"),
        false => Check::lost("xwayland", "lost_xwayland"),
    };
    if !xwayland {
        check.fix = vec![missing("Xwayland")];
    }
    all.push(check);
    all
}

fn clipboard(globals: &[String]) -> Check {
    let offered = |name: &str| globals.iter().any(|global| global == name);
    let copied = offered("ext_data_control_manager_v1") || offered("zwlr_data_control_manager_v1");
    let drawn = offered("zwlr_layer_shell_v1");
    let mut check = Check::ok("clipboard");
    for (found, code) in [(copied, "clipboard"), (drawn, "lost_overlay")] {
        if found {
            check.state = State::Warning;
            check.lost.push(text(code));
        }
    }
    check
}

#[cfg(test)]
mod tests;
