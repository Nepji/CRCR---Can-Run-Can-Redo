//! ADR 2.9: the Wayland socket for a sandbox, and what a program can ask for through it.
//! The compositor's answers are checked, not trusted.
use super::keeper::poll_until;
use super::stage;
use crate::error::{Args, Error, Kind, Result, Warning};
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, openat, unlinkat};
use rustix::io::{Errno, read, retry_on_intr};
use rustix::net::{
    AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix,
    SocketFlags, SocketType, bind, connect as connect_to, listen, sendmsg, socket_with,
};
use rustix::pipe::{PipeFlags, pipe_with};
use std::ffi::OsString;
use std::io::{self, IoSlice};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const SOCKET: &str = "wayland.sock";
/// For everything here together.
const LIMIT: Duration = Duration::from_secs(2);
const MAX_ANSWER: usize = 4096;
/// Of one connection.
const MAX_BYTES: usize = 256 << 10;

const MANAGER: &str = "wp_security_context_manager_v1";
/// Capture, input and other windows: never offered to a sandbox, not even behind a context.
const BLOCKED: [&str; 12] = [
    "zwlr_screencopy_manager_v1",
    "ext_image_copy_capture_manager_v1",
    "zwlr_export_dmabuf_manager_v1",
    "zkde_screencast_unstable_v1",
    "hyprland_toplevel_export_manager_v1",
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "org_kde_kwin_fake_input",
    "zwp_input_method_manager_v2",
    "zwlr_foreign_toplevel_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "org_kde_plasma_window_management",
];
// shortcut: `wp_drm_lease_device_v1` passes; its descriptor has no master rights, and Mutter offers it to every
// client. Block it once GNOME has security contexts.
const ALLOWED_FAMILIES: [&str; 5] = ["wl_", "xdg_", "wp_", "zxdg_", "gtk_primary_selection"];
/// Without a context. They act on the program's own windows only.
const ALLOWED: [&str; 14] = [
    "gtk_shell1",
    "zwp_idle_inhibit_manager_v1",
    "zwp_input_timestamps_manager_v1",
    "zwp_keyboard_shortcuts_inhibit_manager_v1",
    "zwp_linux_dmabuf_v1",
    "zwp_linux_explicit_synchronization_v1",
    "zwp_pointer_constraints_v1",
    "zwp_pointer_gestures_v1",
    "zwp_primary_selection_device_manager_v1",
    "zwp_relative_pointer_manager_v1",
    "zwp_tablet_manager_v1",
    "zwp_tablet_manager_v2",
    "zwp_text_input_manager_v1",
    "zwp_text_input_manager_v3",
];

#[derive(Debug)]
pub struct Display {
    /// The socket whose globals were checked; to be mounted through this descriptor.
    pub socket: OwnedFd,
    /// The compositor takes new clients on `socket` as long as this is open.
    pub context: Option<OwnedFd>,
}

/// No display: with a warning, or without one if there is no graphical session.
type Found = (Option<Display>, Option<Warning>);

/// What the user's session says; empty counts as unset.
struct Session {
    wayland: Option<OsString>,
    runtime: Option<PathBuf>,
    x11: bool,
}

impl Session {
    fn load() -> Session {
        let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Session {
            wayland: var("WAYLAND_DISPLAY"),
            runtime: var("XDG_RUNTIME_DIR").map(PathBuf::from),
            // Never used itself: X11 cannot be isolated.
            x11: var("DISPLAY").is_some(),
        }
    }

    fn any(&self) -> bool {
        self.wayland.is_some() || self.x11
    }
}

/// Whether the caller comes from a desktop.
pub fn desktop() -> bool {
    Session::load().any()
}

/// `dir`: the runtime folder of the unit `id`. Err: a context that failed, or, if the engine needs a
/// display, the warning about having none. Without any session there is no warning, so no error either.
pub fn connect(dir: BorrowedFd<'_>, id: &str, needs_display: bool) -> Result<Found> {
    needed(connect_in(&Session::load(), dir, id)?, needs_display)
}

fn needed(found: Found, needs_display: bool) -> Result<Found> {
    match found {
        (None, Some(why)) if needs_display => Err(refusal(&why)),
        found => Ok(found),
    }
}

/// What a program that needs a window is told where `why` there is none.
fn refusal(why: &Warning) -> Error {
    let code = match why.code {
        "x11_no_window" => "x11_only",
        code => code,
    };
    Error::new(Kind::Refused, code, why.args.clone())
}

/// `refusal` for a program that would join: not its desktop is the reason.
pub fn joiner_refusal(why: &Warning) -> Error {
    refusal(why).because("the sandbox is already running without a display")
}

fn nothing(code: &'static str, args: Args) -> Result<Found> {
    Ok((None, Some(Warning { code, args })))
}

fn connect_in(session: &Session, dir: BorrowedFd<'_>, id: &str) -> Result<Found> {
    let until = Instant::now() + LIMIT;
    if !session.any() {
        return Ok((None, None));
    }
    // The default name only tells X11 from a start over ssh, which must not open windows on the desktop.
    let name = session.wayland.clone().unwrap_or("wayland-0".into());
    let path = session.runtime.clone().unwrap_or_default().join(name);
    let reached = if path.is_absolute() {
        open(CWD, &path, OFlags::empty()).and_then(|socket| Ok((Wire::to(&socket, until)?, socket)))
    } else {
        Err(Errno::NOENT.into())
    };
    let named = session.wayland.is_some();
    let absent = |error: &io::Error| {
        let gone = [Errno::NOENT, Errno::CONNREFUSED].map(|errno| Some(errno.raw_os_error()));
        gone.contains(&error.raw_os_error())
    };
    match reached {
        Ok((wire, socket)) if named => decide(wire, socket, dir, id),
        Ok(_) => failed(io::Error::other("WAYLAND_DISPLAY is not set")),
        Err(error) if named && !absent(&error) => failed(error),
        Err(_) if session.x11 => nothing("x11_no_window", vec![]),
        Err(_) => Ok((None, None)),
    }
}

fn failed(cause: io::Error) -> Result<Found> {
    nothing("wayland_failed", vec![("reason", cause.to_string())])
}

/// What a sandbox gets of the host's `socket`, to which `wire` is connected.
fn decide(mut wire: Wire, socket: OwnedFd, dir: BorrowedFd<'_>, id: &str) -> Result<Found> {
    let globals = match wire.globals() {
        Ok(globals) => globals,
        Err(error) => return failed(error),
    };
    let manager = globals.iter().find(|(_, name)| name == MANAGER);
    let (display, open) = match manager {
        None => {
            let context = None;
            (Display { socket, context }, too_open(&globals, false))
        }
        // Never the host's socket instead.
        Some((manager, _)) => behind_context(wire, *manager, dir, id).map_err(|cause| {
            forget(dir);
            let args = vec![("part", "Wayland".into())];
            Error::new(Kind::Failed, "build_failed", args).because(cause)
        })?,
    };
    if let Some(name) = open {
        if display.context.is_some() {
            forget(dir);
        }
        return nothing("wayland_open", vec![("name", name)]);
    }
    Ok((Some(display), None))
}

/// Best effort: the next start removes it too.
fn forget(dir: BorrowedFd<'_>) {
    let _ = unlinkat(dir, SOCKET, AtFlags::empty());
}

/// The first global that a sandbox must not get.
fn too_open(globals: &[(u32, String)], context: bool) -> Option<String> {
    let bad = |name: &str| {
        if context {
            return BLOCKED.contains(&name);
        }
        let family = |start: &&str| name.starts_with(*start);
        !ALLOWED.contains(&name) && !ALLOWED_FAMILIES.iter().any(family)
    };
    let mut names = globals.iter().map(|(_, name)| name);
    names.find(|name| bad(name)).cloned()
}

/// The socket of a new security context, and what is too open on it.
fn behind_context(
    mut wire: Wire,
    manager: u32,
    dir: BorrowedFd<'_>,
    id: &str,
) -> io::Result<(Display, Option<String>)> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let listener = socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    bind(&listener, &stage::address(dir, SOCKET)?)?;
    listen(&listener, 128)?;
    let context = Some(wire.context(manager, listener.as_fd(), id)?);
    let until = wire.until;
    // The program comes later than this too: the context must outlive the connection that made it.
    drop(wire);
    let socket = open(dir, Path::new(SOCKET), OFlags::NOFOLLOW)?;
    let open = too_open(&Wire::to(&socket, until)?.globals()?, true);
    Ok((Display { socket, context }, open))
}

fn open(dir: BorrowedFd<'_>, path: &Path, flags: OFlags) -> io::Result<OwnedFd> {
    let flags = flags | OFlags::PATH | OFlags::CLOEXEC;
    Ok(openat(dir, path, flags, Mode::empty())?)
}

/// The names of the globals on a socket that `connect` gave, for `doctor`.
pub fn offered(socket: &OwnedFd) -> io::Result<Vec<String>> {
    let globals = Wire::to(socket, Instant::now() + LIMIT)?.globals()?;
    Ok(globals.into_iter().map(|(_, name)| name).collect())
}

/// `wl_display`, and the numbers that this client gives out.
const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
const LISTED: u32 = 3;
const CONTEXTS: u32 = 4;
const CONTEXT: u32 = 5;
const COMMITTED: u32 = 6;

/// A connection to a compositor.
struct Wire {
    socket: OwnedFd,
    until: Instant,
    buffer: Vec<u8>,
    received: usize,
}

impl Wire {
    fn new(socket: OwnedFd, until: Instant) -> Wire {
        Wire {
            socket,
            until,
            buffer: vec![],
            received: 0,
        }
    }

    /// Through the descriptor: this and the mount reach the same socket, whatever its name does.
    fn to(at: &OwnedFd, until: Instant) -> io::Result<Wire> {
        let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
        let socket = socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
        let at = SocketAddrUnix::new(format!("/proc/self/fd/{}", at.as_raw_fd()))?;
        connect_to(&socket, &at)?;
        Ok(Wire::new(socket, until))
    }

    /// The numbers and names of all globals.
    fn globals(&mut self) -> io::Result<Vec<(u32, String)>> {
        self.send(DISPLAY, 1, &REGISTRY.to_ne_bytes(), &[])?;
        self.sync(LISTED)
    }

    /// Returns the end of the pipe that keeps the context alive.
    fn context(&mut self, manager: u32, listener: BorrowedFd<'_>, id: &str) -> io::Result<OwnedFd> {
        let (theirs, ours) = pipe_with(PipeFlags::CLOEXEC)?;
        let version = 1_u32.to_ne_bytes();
        let new = CONTEXTS.to_ne_bytes();
        let bound = [&manager.to_ne_bytes(), &*string(MANAGER), &version, &new].concat();
        self.send(REGISTRY, 0, &bound, &[])?;
        let files = [listener, theirs.as_fd()];
        self.send(CONTEXTS, 1, &CONTEXT.to_ne_bytes(), &files)?;
        self.send(CONTEXT, 1, &string("org.crcr"), &[])?;
        self.send(CONTEXT, 2, &string("org.crcr"), &[])?;
        self.send(CONTEXT, 3, &string(id), &[])?;
        self.send(CONTEXT, 4, &[], &[])?;
        self.sync(COMMITTED)?;
        Ok(ours)
    }

    /// Waits until everything sent has been handled; returns the globals that came meanwhile.
    fn sync(&mut self, callback: u32) -> io::Result<Vec<(u32, String)>> {
        self.send(DISPLAY, 0, &callback.to_ne_bytes(), &[])?;
        let mut globals = vec![];
        loop {
            let (object, opcode, body) = self.message()?;
            match (object, opcode) {
                (DISPLAY, 0) => return Err(io::Error::other("the desktop refused a request")),
                (REGISTRY, 0) => {
                    globals.push(global(&body).ok_or_else(wrong)?);
                }
                (object, 0) if object == callback => return Ok(globals),
                _ => {}
            }
        }
    }

    /// Object, opcode and the rest of the next message.
    fn message(&mut self) -> io::Result<(u32, u16, Vec<u8>)> {
        loop {
            if let (Some(object), Some(word)) = (number(&self.buffer, 0), number(&self.buffer, 4)) {
                let size = (word >> 16) as usize;
                if !(8..=MAX_ANSWER).contains(&size) || !size.is_multiple_of(4) {
                    return Err(wrong());
                }
                if self.buffer.len() >= size {
                    let body = self.buffer.drain(..size).skip(8).collect();
                    return Ok((object, word as u16, body));
                }
            }
            let mut fds = [PollFd::new(&self.socket, PollFlags::IN)];
            // The clock too: a flood keeps the socket readable.
            if poll_until(&mut fds, self.until)? == 0 || Instant::now() >= self.until {
                return Err(Errno::TIMEDOUT.into());
            }
            let mut bytes = [0; MAX_ANSWER];
            let count = match retry_on_intr(|| read(&self.socket, &mut bytes)) {
                Err(Errno::AGAIN) => continue,
                count => count?,
            };
            self.received += count;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if self.received > MAX_BYTES {
                return Err(wrong());
            }
            self.buffer.extend(&bytes[..count]);
        }
    }

    /// A full or closed socket is an error: all requests together fit into an empty one.
    fn send(
        &self,
        object: u32,
        opcode: u32,
        body: &[u8],
        files: &[BorrowedFd<'_>],
    ) -> io::Result<()> {
        let size = 8 + body.len();
        let word = (size as u32) << 16 | opcode;
        let bytes = [&object.to_ne_bytes(), &word.to_ne_bytes(), body].concat();
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !files.is_empty() && !control.push(SendAncillaryMessage::ScmRights(files)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let data = [IoSlice::new(&bytes)];
        let sent =
            retry_on_intr(|| sendmsg(&self.socket, &data, &mut control, SendFlags::NOSIGNAL))?;
        if sent != size {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }
}

fn wrong() -> io::Error {
    io::Error::other("the desktop sent a wrong answer")
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at + 4)?;
    Some(u32::from_ne_bytes(word.try_into().ok()?))
}

fn string(text: &str) -> Vec<u8> {
    let length = text.len() + 1;
    let mut bytes = (length as u32).to_ne_bytes().to_vec();
    bytes.extend(text.as_bytes());
    bytes.resize(4 + length.next_multiple_of(4), 0);
    bytes
}

/// Number and name; behind them only the version. None: not exactly that.
fn global(body: &[u8]) -> Option<(u32, String)> {
    let length = number(body, 4)? as usize;
    // Compared first, so that no sum can overflow.
    if length > body.len() || body.len() != 12 + length.next_multiple_of(4) {
        return None;
    }
    let (end, name) = body[8..8 + length].split_last()?;
    // It is shown to the user.
    let plain = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    if *end != 0 || !name.iter().all(plain) {
        return None;
    }
    let name = String::from_utf8(name.to_vec()).ok()?;
    Some((number(body, 0)?, name))
}

#[cfg(test)]
mod tests;
