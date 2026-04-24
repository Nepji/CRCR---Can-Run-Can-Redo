//! ADR 2.9: a sound server for one unit, and a second box that plays what it writes into a FIFO.
//! A program gets only that server's socket; the server gets no socket of the host.
use super::keeper::poll_until;
use super::{etc, seccomp, stage, tools};
use crate::store::lock;
use crate::sys;
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, mknodat, open, openat, statat, unlinkat};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, connect, socket_with};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// From the first question to the last.
const READY: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_millis(50);
const KILLED: Duration = Duration::from_secs(3);
const OLDEST: (u32, u32, u32) = (1, 3, 81);
const SOURCE: &str = "crcr-out.monitor";
const SETTINGS: &str = include_str!("../../data/sound/private.conf");

/// Settings on 0; then `pipewire` and `wireplumber`.
const SERVE: &str = r#"cat > /tmp/c.conf; "$1" -c /tmp/c.conf & until [ -S /tmp/core/pipewire-0 ]; do sleep .05; done; exec "$2" -p policy"#;
/// `$0` is the FIFO, the rest the player. While none runs, `cat` empties the FIFO: nobody waits, and
/// no old samples stay as a delay.
const READ: &str = r#"for i in 1 2 3 4; do "$@" "$0"; timeout 1 cat "$0"; done >/dev/null
exec cat "$0" >/dev/null"#;

pub struct Sound {
    /// On the host; for `Given.sound`.
    pub socket: PathBuf,
    /// The `bwrap` of the server, then of the reader, each with its pidfd.
    boxes: Vec<(Child, OwnedFd)>,
    /// Never read: with it the FIFO has a reader even when the player is gone.
    _pipe: OwnedFd,
}

/// `dir` is the unit's runtime folder, `path` its name. Err: why the program starts silent; then
/// nothing is left running.
pub fn start(dir: BorrowedFd<'_>, path: &Path) -> Result<Sound, String> {
    let find = |name: &str| {
        let tool = tools::find(name).and_then(|tool| tool.to_str().map(String::from));
        tool.ok_or_else(|| format!("{name} not found"))
    };
    let (bwrap, pipewire) = (find("bwrap")?, find("pipewire")?);
    let (wireplumber, pactl, pacat) = (find("wireplumber")?, find("pactl")?, find("pacat")?);
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    let host = answering(Path::new(&runtime))?;

    let no_folder = "the sound folder cannot be made";
    let folder = path.join("sound");
    let (Some(folder), Some(host)) = (folder.to_str(), host.to_str()) else {
        return Err(no_folder.into());
    };
    let mut sound = Sound {
        socket: Path::new(folder).join("native"),
        boxes: vec![],
        _pipe: pipe(dir).ok_or(no_folder)?,
    };

    let until = Instant::now() + READY;
    let ask = |tool: &str, args: &[&str]| {
        let left = until.saturating_duration_since(Instant::now());
        tools::ask(Path::new(tool), args, left).ok()
    };
    let found = ask(&pipewire, &["--version"]).and_then(|output| version(&output.stdout));
    if found.ok_or("the version of pipewire is unknown")? < OLDEST {
        return Err("pipewire is older than 1.3.81".into());
    }

    let filters = seccomp::filters().map_err(|_| "the sound server did not start")?;
    let numbers = [&filters.general, &filters.families].map(|file| file.as_raw_fd().to_string());
    let args = server(folder, &numbers, &pipewire, &wireplumber);
    let keep = [filters.general.as_fd(), filters.families.as_fd()];
    etc::memfd("sound", SETTINGS)
        .and_then(|settings| sound.add(&bwrap, &args, settings.into(), &keep))
        .map_err(|_| "the sound server did not start")?;

    // In a box each time: it sees what a program will see, and leaves nothing in the user's home.
    let question = |args: &[&str]| {
        let args = question(folder, &pactl, args);
        ask(&bwrap, &args.iter().map(String::as_str).collect::<Vec<_>>())
    };
    ready(&sound.boxes[0].1, until, || {
        let output = question(&["list", "short", "sources"]);
        output.map_or(vec![], |output| sources(&output.stdout))
    })?;
    if !question(&["load-module", "module-null-sink"]).is_some_and(|output| refused(&output)) {
        return Err("the sound server lets programs load modules".into());
    }
    sound
        .add(&bwrap, &reader(folder, host, &pacat), Stdio::null(), &[])
        .map_err(|_| "the sound player did not start")?;
    Ok(sound)
}

impl Sound {
    fn add(
        &mut self,
        bwrap: &str,
        args: &[String],
        input: Stdio,
        keep: &[BorrowedFd<'_>],
    ) -> io::Result<()> {
        let mut command = Command::new(bwrap);
        command
            .args(args)
            .env_clear()
            .current_dir("/")
            .stdin(input)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = sys::spawn(&mut command, keep)?;
        match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
            Ok(pidfd) => self.boxes.push((child, pidfd)),
            Err(error) => {
                // Best effort: the first error is the one to report.
                let _ = sys::signal_group(child.id(), libc::SIGKILL);
                let _ = child.wait();
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// SIGKILL to both boxes; false if one is still there after 3 s. May be repeated: only `drop` reaps.
    pub fn end(&self) -> bool {
        for (child, _) in &self.boxes {
            // The group: a `bwrap` that has just started does not take its child with it yet. Its number
            // is still its own, as only `drop` reaps. What goes wrong here shows below.
            let _ = sys::signal_group(child.id(), libc::SIGKILL);
        }
        let until = Instant::now() + KILLED;
        self.pidfds()
            .all(|pidfd| poll_until(&mut [PollFd::new(pidfd, PollFlags::IN)], until) == Ok(1))
    }

    pub fn pidfds(&self) -> impl Iterator<Item = &OwnedFd> {
        self.boxes.iter().map(|(_, pidfd)| pidfd)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.end();
        for (child, _) in &mut self.boxes {
            // Never waits; one that is still there is left to process 1.
            let _ = child.try_wait();
        }
    }
}

/// The folder of the host's sound socket, if a server answers there. `PULSE_SERVER` is ignored: it
/// may name another computer.
fn answering(runtime: &Path) -> Result<PathBuf, &'static str> {
    let host = runtime.join("pulse");
    let none = "no host sound socket";
    if !runtime.is_absolute() {
        return Err(none);
    }
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = open(&host, flags, Mode::empty()).map_err(|_| none)?;
    let file = statat(&dir, "native", AtFlags::SYMLINK_NOFOLLOW).map_err(|_| none)?;
    if FileType::from_raw_mode(file.st_mode) != FileType::Socket {
        return Err(none);
    }
    // Never waits, even if the queue of a hanging server is full.
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)
        .and_then(|socket| connect(&socket, &stage::address(dir.as_fd(), "native")?))
        .map_err(|_| "the host's sound server does not answer")?;
    Ok(host)
}

/// A new FIFO `sound/out`, opened before any server can put something else in its place.
fn pipe(dir: BorrowedFd<'_>) -> Option<OwnedFd> {
    let folder = lock::make(dir, "sound").ok()?;
    for name in ["native", "out"] {
        match unlinkat(&folder, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(_) => return None,
        }
    }
    let mode = Mode::RUSR | Mode::WUSR;
    mknodat(&folder, "out", FileType::Fifo, mode, 0).ok()?;
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(&folder, "out", flags, Mode::empty()).ok()
}

/// Until the only source is the monitor of the server's own sink.
fn ready(
    server: &OwnedFd,
    until: Instant,
    mut list: impl FnMut() -> Vec<String>,
) -> Result<(), &'static str> {
    let mut others = false;
    loop {
        let mut fds = [PollFd::new(server, PollFlags::IN)];
        if poll_until(&mut fds, until.min(Instant::now() + STEP)) != Ok(0) {
            return Err("the sound server ended");
        }
        let names = list();
        if names == [SOURCE] {
            return Ok(());
        }
        // A server that starts may show a stand-in for a moment.
        others |= !names.is_empty();
        if Instant::now() >= until {
            return Err(match others {
                true => "the sound server shows other sources",
                false => "the sound server is not ready",
            });
        }
    }
}

// shortcut: hosts with a merged /usr only (Fedora, Debian 12, Arch), else silent; link /bin and /lib as `args::top_folders` when one is supported
fn boxed(more: &[&str]) -> Vec<String> {
    let shared = "--unshare-all --die-with-parent --cap-drop ALL --clearenv --ro-bind /usr /usr \
                  --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
                  --proc /proc --dev /dev --tmpfs /tmp --setenv PATH /usr/bin --setenv HOME /tmp";
    let all = shared.split_whitespace().chain(more.iter().copied());
    all.map(String::from).collect()
}

fn server(folder: &str, filters: &[String; 2], pipewire: &str, wireplumber: &str) -> Vec<String> {
    let [general, families] = filters;
    boxed(&[
        "--bind",
        folder,
        "/tmp/rt",
        "--dir",
        "/tmp/core",
        "--setenv",
        "XDG_RUNTIME_DIR",
        "/tmp/core",
        "--setenv",
        "PULSE_RUNTIME_PATH",
        "/tmp/core",
        "--add-seccomp-fd",
        general,
        "--add-seccomp-fd",
        families,
        "--",
        "/bin/sh",
        "-c",
        SERVE,
        "sh",
        pipewire,
        wireplumber,
    ])
}

/// The host's folder, not its socket: a restarted server makes a new one.
fn reader(folder: &str, host: &str, pacat: &str) -> Vec<String> {
    let out = format!("{folder}/out");
    boxed(&[
        "--ro-bind",
        &out,
        "/tmp/out",
        "--ro-bind",
        host,
        "/tmp/host",
        "--setenv",
        "PULSE_SERVER",
        "unix:/tmp/host/native",
        "--",
        "/bin/sh",
        "-c",
        READ,
        "/tmp/out",
        pacat,
        "-p",
        "--raw",
        "--format=s16le",
        "--rate=48000",
        "--channels=2",
        "--latency-msec=60",
        "--client-name=CRCR",
        "--stream-name=CRCR",
    ])
}

fn question(folder: &str, pactl: &str, args: &[&str]) -> Vec<String> {
    let socket = format!("{folder}/native");
    let mut all = boxed(&[
        "--ro-bind",
        &socket,
        "/tmp/pulse",
        "--setenv",
        "PULSE_SERVER",
        "unix:/tmp/pulse",
        "--",
        pactl,
    ]);
    all.extend(args.iter().map(|arg| arg.to_string()));
    all
}

/// From the line `Linked with libpipewire X.Y.Z`.
fn version(stdout: &[u8]) -> Option<(u32, u32, u32)> {
    let text = String::from_utf8_lossy(stdout);
    let mut lines = text.lines();
    let found = lines.find_map(|line| line.trim().strip_prefix("Linked with libpipewire "))?;
    let numbers: Result<Vec<u32>, _> = found.split('.').map(str::parse).collect();
    match numbers.ok()?[..] {
        [major, minor, patch] => Some((major, minor, patch)),
        _ => None,
    }
}

/// The names in `pactl list short sources`; a line of another form counts as a name.
fn sources(stdout: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(stdout);
    let names = text
        .lines()
        .map(|line| line.split('\t').nth(1).unwrap_or(line));
    names.map(String::from).collect()
}

/// A question that failed for another reason proves nothing.
fn refused(output: &Output) -> bool {
    !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("Access denied")
}

/// Whether the host has the ALSA plugin for PulseAudio; `base` stands for `/`.
pub(super) fn alsa(base: &Path) -> bool {
    let folders = ["lib64", "lib/x86_64-linux-gnu", "lib"];
    folders.iter().any(|folder| {
        let folder = base.join("usr").join(folder).join("alsa-lib");
        folder.join("libasound_module_pcm_pulse.so").is_file()
    })
}

#[cfg(test)]
pub(super) mod tests;
