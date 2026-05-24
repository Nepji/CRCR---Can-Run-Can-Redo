//! The `bwrap` options of a launch (ADR 3.7). Nothing is started here.

use super::gpu::{self, Gpu};
use super::plan::{Plan, engine_missing, target};
use super::view::{self, Step};
use super::{etc, seccomp, sound};
use crate::engines::{Engine, wine};
use crate::error::{Error, Kind, Result, Warning};
use crate::names::{decode, encode, encode_path};
use crate::policy::forbidden::{io_failed, unresolved};
use crate::policy::unit::{Root, inside, open_entry};
use crate::store::grants;
use crate::store::identity::Identity;
use crate::store::tags::{Entry, Limit};
use places::{FOLDER, access, folder, has_lock, identity, missing, unit_found, unit_place};
use rustix::fs::{CWD, FileType, OFlags};
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
mod places;
pub(super) use places::open;

/// What was started or found for this launch.
#[derive(Debug, Default)]
pub struct Given<'a> {
    /// None: no network.
    pub resolv_conf: Option<&'a str>,
    pub wayland: Option<BorrowedFd<'a>>,
    pub sound: Option<&'a Path>,
}
#[derive(Debug, Default)]
pub struct Bwrap {
    /// In `%XX`; `@N` alone, or `/proc/self/fd/@N`, stands for the number of `files[N]`.
    pub args: Vec<String>,
    pub files: Vec<OwnedFd>,
    /// The inside places to compare with `identities`, in `%XX`.
    pub pins: Vec<String>,
    pub identities: Vec<Identity>,
    /// The inside places that must be empty, in `%XX`.
    pub masks: Vec<String>,
    /// As given by `--setenv`, in `%XX`.
    pub env: Vec<(String, String)>,
    pub warnings: Vec<Warning>,
}

impl Bwrap {
    pub(super) fn add(&mut self, words: &[&str]) {
        self.args.extend(words.iter().map(|word| word.to_string()));
    }

    pub(super) fn give(&mut self, option: &str, file: OwnedFd, place: &str) {
        let number = format!("@{}", self.files.len());
        self.files.push(file);
        self.add(&[option, &number, place]);
    }

    /// A folder of the sandbox, compared again from the inside.
    fn pin(&mut self, dir: OwnedFd, path: &Path, place: String) -> Result<()> {
        self.identities.push(identity(&dir, path)?);
        self.give("--bind-fd", dir, &place);
        self.pins.push(place);
        Ok(())
    }

    /// `dir` below a layer in memory: nothing written there reaches it.
    fn overlay(&mut self, dir: OwnedFd, place: &str) {
        let source = format!("/proc/self/fd/@{}", self.files.len());
        self.files.push(dir);
        self.add(&["--overlay-src", &source, "--tmp-overlay", place]);
    }

    fn set(&mut self, name: &str, value: &[u8]) {
        let (name, value) = (encode(name.as_bytes()), encode(value));
        // Such a value would read as a descriptor.
        if !name.starts_with('@') && !value.starts_with('@') {
            self.add(&["--setenv", &name, &value]);
            self.env.push((name, value));
        }
    }
}

/// What a launch takes from the running system.
pub(super) struct Host {
    pub uid: u32,
    pub gid: u32,
    /// Stands for `/`.
    pub base: PathBuf,
    pub lang: Option<OsString>,
    pub term: Option<OsString>,
    pub own: OwnedFd,
    pub gpu: Gpu,
}

/// The caller holds the root's lock. Makes the unit's folders in `.crcr/units`.
pub fn build(plan: &Plan, given: &Given) -> Result<Bwrap> {
    let own = Path::new("/proc/self/exe");
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let host = Host {
        uid: rustix::process::getuid().as_raw(),
        gid: rustix::process::getgid().as_raw(),
        base: "/".into(),
        lang: std::env::var_os("LANG"),
        term: std::env::var_os("TERM"),
        own: rustix::fs::open(own, flags, rustix::fs::Mode::empty())
            .map_err(|error| io_failed(own, error))?,
        gpu: gpu::find()?,
    };
    build_with(plan, given, &host)
}

pub(super) fn build_with(plan: &Plan, given: &Given, host: &Host) -> Result<Bwrap> {
    let viewer = plan.request.viewer;
    if viewer && plan.unit.id.is_empty() {
        return Err(io_failed(&plan.request.file, "it is not the viewer's copy"));
    }
    let mut bwrap = Bwrap::default();
    let no_net = plan
        .unit
        .limits
        .iter()
        .any(|active| active.limit == Limit::NoNet);
    let names = given.resolv_conf.filter(|_| !no_net && !viewer);
    let run = format!("/run/user/{}", host.uid);

    bwrap.add(&["--unshare-user", "--disable-userns"]);
    bwrap.add(&[
        "--uid",
        &host.uid.to_string(),
        "--gid",
        &host.gid.to_string(),
    ]);
    bwrap.add(&[
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-cgroup-try",
    ]);
    if names.is_none() {
        bwrap.add(&["--unshare-net"]);
    }
    bwrap.add(&["--hostname", "crcr", "--cap-drop", "ALL", "--new-session"]);
    bwrap.add(&["--die-with-parent", "--as-pid-1", "--clearenv"]);
    let filters = seccomp::filters()?;
    for filter in [filters.general, filters.families] {
        let number = format!("@{}", bwrap.files.len());
        bwrap.files.push(filter);
        bwrap.add(&["--add-seccomp-fd", &number]);
    }
    bwrap.add(&["--ro-bind", "/usr", "/usr"]);
    top_folders(&mut bwrap, host)?;
    bwrap.add(&["--tmpfs", "/etc"]);
    etc::add(&mut bwrap, host, &plan.unit.id, names.unwrap_or_default())?;
    bwrap.add(&["--proc", "/proc"]);
    if host.base.join("proc/driver").try_exists().unwrap_or(true) {
        bwrap.add(&["--tmpfs", "/proc/driver"]);
    }
    bwrap.add(&[
        "--dev",
        "/dev",
        "--dev-bind-try",
        "/dev/ntsync",
        "/dev/ntsync",
    ]);
    bwrap.add(&["--perms", "1777", "--tmpfs", "/tmp", "--tmpfs", "/var"]);
    bwrap.add(&["--perms", "1777", "--dir", "/var/tmp", "--tmpfs", "/run"]);
    bwrap.add(&["--perms", "0700", "--dir", &run]);
    let engine = &plan.engine;
    if engine.engine == Engine::Wine && !engine.folder.starts_with("/usr") {
        let wine = engine_folder(plan)?;
        bwrap.give("--ro-bind-fd", wine, &encode_path(&engine.folder));
    }
    bwrap.args.extend(host.gpu.args.iter().cloned());
    let processors = "/sys/devices/system/cpu";
    bwrap.add(&["--ro-bind", processors, processors]);
    let own = host.own.try_clone();
    let own = own.map_err(|error| io_failed(Path::new("/proc/self/exe"), error))?;
    bwrap.give("--ro-bind-fd", own, "/run/crcr");

    root_view(&mut bwrap, plan)?;
    unit_places(&mut bwrap, plan)?;
    let sound = given.sound.filter(|_| !viewer);
    if let Some(socket) = given.wayland {
        let place = format!("{run}/wayland-0");
        let socket = socket.try_clone_to_owned();
        let socket = socket.map_err(|error| io_failed(Path::new(&place), error))?;
        bwrap.give("--ro-bind-fd", socket, &place);
    }
    if let Some(socket) = sound {
        bwrap.add(&[
            "--ro-bind",
            &encode_path(socket),
            &format!("{run}/pulse/native"),
        ]);
        if sound::alsa(&host.base) {
            let place = "/etc/asound.conf";
            let text = "pcm.!default { type pulse }\nctl.!default { type pulse }\n";
            let file = etc::memfd("asound.conf", text);
            let file = file.map_err(|error| io_failed(Path::new(place), error))?;
            bwrap.add(&["--perms", "0444"]);
            bwrap.give("--ro-bind-data", file, place);
        }
    }
    bwrap.add(&["--remount-ro", "/etc", "--remount-ro", "/"]);

    bwrap.set("HOME", b"/home/user");
    bwrap.set("USER", b"user");
    bwrap.set("LOGNAME", b"user");
    bwrap.set("PATH", b"/usr/bin:/usr/sbin");
    // Without any, Wine cannot open a file whose name is not ASCII.
    let lang = host.lang.as_deref().and_then(harmless);
    bwrap.set("LANG", lang.unwrap_or("C.UTF-8").as_bytes());
    if let Some(term) = host.term.as_deref().and_then(harmless) {
        bwrap.set("TERM", term.as_bytes());
    }
    bwrap.set("XDG_RUNTIME_DIR", run.as_bytes());
    if given.wayland.is_some() {
        bwrap.set("XDG_SESSION_TYPE", b"wayland");
        bwrap.set("WAYLAND_DISPLAY", b"wayland-0");
    }
    if sound.is_some() {
        bwrap.set(
            "PULSE_SERVER",
            format!("unix:{run}/pulse/native").as_bytes(),
        );
    }
    for (name, value) in &host.gpu.env {
        bwrap.set(name, value.as_bytes());
    }
    bwrap.add(&["--chdir", "/"]);
    if plan.request.once {
        bwrap.warnings.push(Warning {
            code: "once_starts",
            args: vec![],
        });
    }
    bwrap.warnings.extend(host.gpu.warnings.iter().cloned());
    Ok(bwrap)
}

/// `/bin` and the like: links into `/usr`, or folders of their own.
fn top_folders(bwrap: &mut Bwrap, host: &Host) -> Result<()> {
    for name in ["bin", "sbin", "lib", "lib32", "lib64", "libx32"] {
        let (path, place) = (host.base.join(name), format!("/{name}"));
        let failed = |error| io_failed(&path, error);
        let kind = match path.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            other => other.map_err(failed)?,
        };
        if kind.is_symlink() {
            let text = encode_path(&std::fs::read_link(&path).map_err(failed)?);
            if !text.starts_with('@') {
                bwrap.add(&["--symlink", &text, &place]);
            }
        } else if kind.is_dir() {
            bwrap.add(&["--ro-bind", &place, &place]);
        }
    }
    Ok(())
}

fn root_view(bwrap: &mut Bwrap, plan: &Plan) -> Result<()> {
    let root = &plan.root;
    if plan.request.viewer {
        let dir = root.dir.try_clone();
        let dir = dir.map_err(|error| io_failed(&root.path, error))?;
        return bwrap.pin(dir, &root.path, "/sandbox".into());
    }
    let place = |path: &Path| match encode_path(path).as_str() {
        "." => "/sandbox".to_string(),
        name => format!("/sandbox/{name}"),
    };
    let show = |bwrap: &mut Bwrap, path: &Path| {
        let dir = folder(root, path)?;
        if plan.request.once {
            bwrap.overlay(dir, &place(path));
            return Ok(());
        }
        bwrap.pin(dir, &root.path.join(path), place(path))
    };
    let steps = view::walk(&root.tags, &plan.flagged, &plan.unit.folder, false)?;
    let alone = |step: &Step| matches!(step, Step::Own { mask, .. } if mask == Path::new("."));
    if !steps.first().is_some_and(alone) {
        show(bwrap, Path::new("."))?;
        let own = "/sandbox/.crcr";
        bwrap.add(&["--tmpfs", own, "--remount-ro", own]);
        bwrap.masks.push(own.into());
    }
    for step in &steps {
        match step {
            // Seen through the layer above it, and checked all the same.
            Step::Pin(path) if plan.request.once => drop(folder(root, path)?),
            Step::Pin(path) => show(bwrap, path)?,
            Step::Mask(path) => {
                let mask = place(path);
                bwrap.add(&["--tmpfs", &mask, "--remount-ro", &mask]);
                bwrap.masks.push(mask);
            }
            Step::Own { mask, unit } => {
                let mask = place(mask);
                bwrap.add(&["--tmpfs", &mask]);
                show(bwrap, unit)?;
                bwrap.add(&["--remount-ro", &mask]);
            }
        }
    }
    Ok(())
}

fn unit_places(bwrap: &mut Bwrap, plan: &Plan) -> Result<()> {
    if plan.request.viewer {
        bwrap.add(&["--perms", "0700", "--tmpfs", "/home/user"]);
        return Ok(());
    }
    let place = |name, kind| unit_place(&plan.root, &plan.unit.id, name, kind);
    let once = plan.request.once;
    if once {
        bwrap.add(&["--perms", "0700", "--tmpfs", "/home/user"]);
    } else {
        let home = place("home", FileType::Directory)?;
        bwrap.give("--bind-fd", home, "/home/user");
    }
    match &plan.engine.engine {
        Engine::Native => {}
        Engine::Wine => give_prefix(bwrap, plan, "wine")?,
        Engine::Proton(_) => {
            let proton = engine_folder(plan)?;
            let lock = has_lock(&proton);
            give_prefix(bwrap, plan, "proton")?;
            bwrap.give("--ro-bind-fd", proton, "/proton");
            if lock && once {
                // The script of Proton locks it for writing.
                let empty = etc::memfd("dist.lock", "");
                let empty = empty.map_err(|e| io_failed(Path::new("/proton/dist.lock"), e))?;
                bwrap.give("--bind-data", empty, "/proton/dist.lock");
            } else if lock {
                let lock = place("dist.lock", FileType::RegularFile)?;
                bwrap.give("--bind-fd", lock, "/proton/dist.lock");
            }
        }
    }
    if let Some(grant) = &plan.unit.access {
        let target = target(grant);
        let write = grant.mode == grants::Mode::Rw && !once;
        let option = if write { "--bind-fd" } else { "--ro-bind-fd" };
        let place = encode(inside(&target).as_bytes());
        bwrap.give(option, access(&target)?, &place);
    }
    Ok(())
}

fn give_prefix(bwrap: &mut Bwrap, plan: &Plan, name: &str) -> Result<()> {
    let (root, id, kind) = (&plan.root, &plan.unit.id, FileType::Directory);
    let once = plan.request.once;
    let prefix = if once {
        unit_found(root, id, name, kind)?
    } else {
        Some(unit_place(root, id, name, kind)?)
    };
    let new = (prefix.as_ref()).is_none_or(|prefix| missing(prefix, wine::READY));
    // The first start is slow and silent.
    if new {
        let code = if once {
            "wine_first_once"
        } else {
            "wine_first_start"
        };
        bwrap.warnings.push(Warning { code, args: vec![] });
    }
    match prefix {
        Some(prefix) if !once => bwrap.give("--bind-fd", prefix, "/prefix"),
        Some(prefix) if !new => bwrap.overlay(prefix, "/prefix"),
        // Nothing of the host: an unfinished prefix stays as it is.
        _ => bwrap.add(&["--perms", "0700", "--tmpfs", "/prefix"]),
    }
    Ok(())
}

fn engine_folder(plan: &Plan) -> Result<OwnedFd> {
    open(CWD, &plan.engine.folder, FOLDER).map_err(|error| {
        engine_missing(&plan.engine.engine, &plan.request, &plan.unit).because(error)
    })
}

/// A locale or terminal name, not any text the user's environment holds.
fn harmless(value: &OsStr) -> Option<&str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.@-".contains(c);
    let value = value.to_str()?;
    let fits = (1..=32).contains(&value.len()) && value.chars().all(plain);
    (fits && !value.starts_with('@')).then_some(value)
}

#[cfg(test)]
pub(super) mod tests;
