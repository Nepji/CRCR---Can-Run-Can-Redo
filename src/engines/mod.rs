mod find;
pub mod native;
pub mod proton;
pub mod wine;
use crate::error::{Args, Error, Kind, Result};
use crate::names::encode_path;
use crate::policy::forbidden::{io_failed, typed, unresolved};
use find::Places;
use rustix::fs::OFlags;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    Wine,
    Proton(String),
    Native,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub engine: Engine,
    pub folder: PathBuf,
}
/// What an engine adds to a launch.
#[derive(Debug, Default)]
pub struct Parts {
    pub argv: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub stop: Vec<String>,
    /// Host folder or file, inside path, writable.
    pub mounts: Vec<(PathBuf, String, bool)>,
    pub needs_display: bool,
    pub needs_xwayland: bool,
}
/// Whether `file` names a program on the unit's drive C:. A resolved host path begins with `/`.
pub fn on_c(file: &Path) -> bool {
    let file = file.as_os_str().as_bytes();
    file.starts_with(br"C:\") || file.starts_with(br"c:\")
}

/// `file` is the inside path or one on drive C:; `first` is false for a program that joins.
/// `program` is the same file on the host, or again the one on drive C:.
pub fn parts(
    engine: &Installed,
    file: &Path,
    program: &Path,
    args: &[OsString],
    first: bool,
) -> Result<Parts> {
    match engine.engine {
        Engine::Wine => wine::parts(engine, file, args, first),
        Engine::Proton(_) => proton::parts(file, program, args),
        Engine::Native => native::parts(engine, file, args, first),
    }
}
/// Whether `file`, on the host or on drive C:, cannot do without a display.
pub fn needs_window(engine: &Installed, file: &Path) -> bool {
    match engine.engine {
        Engine::Wine => wine::needs_window(file),
        Engine::Proton(_) => true,
        Engine::Native => false,
    }
}
/// Wine, then every Proton in the order of ADR 2.7; `native` is not in the list.
pub fn installed() -> Result<Vec<Installed>> {
    Ok(find::installed_in(&Places::load()?))
}
/// The installed engine for `wine`, `proton` or `proton:NAME`; `source` says who chose it.
pub fn resolve(name: &str, source: &str) -> Result<Installed> {
    pick(name, source, &installed()?)
}
/// Rule 6 of ADR 2.3. The caller adds `folder` to `engine_choice`.
pub fn choose(file: &Path, asked: Option<&str>, folder: Option<&str>) -> Result<Installed> {
    choose_in(file, asked, folder, installed)
}

/// `installed` is asked for Windows files only.
fn choose_in(
    file: &Path,
    asked: Option<&str>,
    folder: Option<&str>,
    installed: impl FnOnce() -> Result<Vec<Installed>>,
) -> Result<Installed> {
    // Not `file_name`, which would drop the `/` of `C:\a.exe/`.
    let name = file.as_os_str().as_bytes().to_ascii_lowercase();
    let exe = name.ends_with(b".exe");
    let windows = exe || name.ends_with(b".msi") || name.ends_with(b".bat");
    // Before `typed`: the host opens nothing from such a string.
    if on_c(file) {
        if !windows {
            return Err(wrong(asked.unwrap_or("wine")));
        }
        return choose_windows(exe, asked, folder, &installed()?);
    }
    let file = &typed(file);
    let not_a_file = || refused("not_a_file", vec![("path", encode_path(file))]);
    // Non-blocking: a FIFO must not hang the command.
    let flags = OFlags::NONBLOCK | OFlags::NOCTTY;
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(file);
    let opened = opened.map_err(|error| match error.raw_os_error() {
        // A socket or a device without a driver.
        Some(libc::ENXIO | libc::ENODEV) => not_a_file(),
        _ => unresolved(file, error),
    })?;
    let meta = opened.metadata().map_err(|error| io_failed(file, error))?;
    if !meta.is_file() {
        return Err(not_a_file());
    }
    let mut start = Vec::new();
    let read = opened.take(4).read_to_end(&mut start);
    read.map_err(|error| io_failed(file, error))?;

    if !windows {
        let linux = start == b"\x7fELF" || start.starts_with(b"#!");
        if !linux || asked.is_some() {
            return Err(wrong(asked.unwrap_or("native")));
        }
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(refused("not_executable", vec![("file", encode_path(file))]));
        }
        return Ok(Installed {
            engine: Engine::Native,
            folder: PathBuf::new(),
        });
    }
    choose_windows(exe, asked, folder, &installed()?)
}

/// `proton`: whether Proton can start the file.
fn choose_windows(
    proton: bool,
    asked: Option<&str>,
    folder: Option<&str>,
    all: &[Installed],
) -> Result<Installed> {
    let chosen = match (asked, folder) {
        (Some(name), _) => pick(name, "--engine", all)?,
        (None, Some(name)) => pick(name, "tags.toml", all)?,
        (None, None) if all.is_empty() => return Err(missing("Wine or Proton", "default")),
        (None, None) => pick("wine", "default", all).or_else(|_| pick("proton", "default", all))?,
    };
    match &chosen.engine {
        Engine::Proton(name) if !proton => Err(wrong(&format!("proton:{name}"))),
        _ => Ok(chosen),
    }
}

/// Never another engine than the one named.
fn pick(name: &str, source: &str, all: &[Installed]) -> Result<Installed> {
    let fits = |one: &&Installed| match &one.engine {
        Engine::Wine => name == "wine",
        Engine::Proton(own) => name == "proton" || name.strip_prefix("proton:") == Some(own),
        Engine::Native => false,
    };
    let found: Vec<&Installed> = all.iter().filter(fits).collect();
    match found[..] {
        [] => Err(missing(name, source)),
        [one] => Ok(one.clone()),
        _ => {
            let names = found.iter().filter_map(|one| match &one.engine {
                Engine::Proton(name) => Some(name.as_str()),
                _ => None,
            });
            let names = names.collect::<Vec<_>>().join(", ");
            Err(refused("engine_choice", vec![("names", names)]))
        }
    }
}

fn wrong(engine: &str) -> Error {
    refused("engine_wrong", vec![("engine", engine.into())])
}

fn missing(engine: &str, source: &str) -> Error {
    let args = vec![("engine", engine.into()), ("source", source.into())];
    refused("engine_missing", args)
}

fn refused(code: &'static str, args: Args) -> Error {
    Error::new(Kind::Refused, code, args)
}

#[cfg(test)]
mod tests;
