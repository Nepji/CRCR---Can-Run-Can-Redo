//! The refusal list of ADR 2.5. It compares paths: a second mount of a closed folder is not recognised.

use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use crate::store::known;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
mod own;
mod resolve;
pub use own::{check_new, check_own, own_place};
use resolve::{endless, follow, gone, new_folder, user_dirs};
pub(crate) use resolve::{io_failed, read_small, typed, unresolved};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Read,
    Write,
    TakeOut,
    SandboxRoot,
}
/// Resolves `target` and checks it against ADR 2.5; returns the resolved path.
/// `SandboxRoot` without `root` is `init`: the last part may be missing. With `root` it is a launch.
pub fn check(target: &Path, purpose: Purpose, root: Option<&Path>) -> Result<PathBuf> {
    // A broken `sandboxes.toml` must not stop `status` and repair.
    let launch = purpose == Purpose::SandboxRoot && root.is_some();
    check_in(target, purpose, root, &Host::load(!launch)?, || {})
}

/// What the list depends on besides the target.
#[derive(Debug, Default)]
pub(crate) struct Host {
    pub(crate) home: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `PATH`.
    pub(crate) config: Option<PathBuf>,
    pub(crate) data: Option<PathBuf>,
    pub(crate) path: Option<OsString>,
    /// The known sandboxes.
    pub(crate) roots: Vec<PathBuf>,
    /// The places of the running `crcr` (rule 7).
    pub(crate) own: Vec<PathBuf>,
}

impl Host {
    pub(crate) fn load(roots: bool) -> Result<Host> {
        let var = |name| std::env::var_os(name);
        Ok(Host {
            home: std::env::home_dir(),
            config: var("XDG_CONFIG_HOME").map(PathBuf::from),
            data: var("XDG_DATA_HOME").map(PathBuf::from),
            path: var("PATH"),
            roots: if roots { known::load()? } else { vec![] },
            // Empty for `find_root`: `status` and `stop` work for a copy inside a sandbox.
            own: if roots { own::own()? } else { vec![] },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Type {
    File,
    Folder,
    Other,
}

/// What is closed besides the place itself and every folder that contains it.
#[derive(Debug, Clone, Copy)]
enum Scope {
    All,
    /// All but `media/USER/DISK`.
    Run,
    /// For access all, else names that start with a dot.
    Temp,
    /// Files directly in it.
    Desktop,
    /// Nothing: a link or a `..` on the way to the place. Who can change it decides where it leads.
    Link,
}

#[derive(Debug)]
struct Place {
    /// Number in ADR 2.5.
    rule: u8,
    scope: Scope,
    path: PathBuf,
}

impl Place {
    fn reason(&self, target: &Path, kind: Type, purpose: Purpose) -> Option<&'static str> {
        // Rule 7: a folder around the tool may be read or filled, not changed by programs.
        let around = self.path.starts_with(target) && (self.rule != 7 || starts_programs(purpose));
        let inside = target.strip_prefix(&self.path).ok();
        let closed = inside.is_some_and(|rest| match self.scope {
            Scope::All => true,
            Scope::Run => !(rest.starts_with("media") && rest.components().count() >= 3),
            Scope::Temp => {
                matches!(purpose, Purpose::Read | Purpose::Write)
                    || rest.as_os_str().as_bytes().starts_with(b".")
            }
            Scope::Desktop => kind != Type::Folder && rest.components().count() == 1,
            Scope::Link => false,
        });
        (around || closed).then_some(match self.rule {
            1 => "crcr keeps its settings there",
            2 if inside.is_none() => "it contains a sandbox",
            2 => "it belongs to a sandbox",
            3 => "it is a hidden entry of your home folder, or contains one",
            4 => "it is a system folder, or contains one",
            7 => "crcr itself lies there",
            _ => "this computer starts programs from there",
        })
    }
}

/// `step` is called after the target is resolved.
pub(crate) fn check_in(
    target: &Path,
    purpose: Purpose,
    root: Option<&Path>,
    host: &Host,
    step: impl FnOnce(),
) -> Result<PathBuf> {
    let init = purpose == Purpose::SandboxRoot && root.is_none();
    let typed = typed(target);
    let real = match std::fs::canonicalize(&typed) {
        Err(error) if gone(&error) && init => new_folder(&typed)?,
        other => other.map_err(|error| unresolved(&typed, error))?,
    };
    step();
    // The links come from the same walk as the result they are trusted for.
    let (end, passed) = follow(&typed)?;
    if end.as_ref() != Some(&real) {
        return Err(io_failed(&typed, "it changed while it was checked"));
    }
    if purpose == Purpose::SandboxRoot && root.is_some_and(|root| root != real) {
        return Err(io_failed(&typed, "the folder was replaced"));
    }
    let kind = match std::fs::symlink_metadata(&real) {
        Ok(meta) if meta.is_file() => Type::File,
        Ok(meta) if meta.is_dir() => Type::Folder,
        Ok(_) => Type::Other,
        Err(error) if error.kind() == ErrorKind::NotFound && init => Type::Folder,
        Err(error) => return Err(io_failed(&real, error)),
    };
    let refused = |reason: String| {
        let (code, place, path) = match purpose {
            Purpose::SandboxRoot => ("bad_place", "folder", &real),
            _ => ("target_forbidden", "path", &typed),
        };
        let args = vec![(place, encode_path(path)), ("reason", reason)];
        Error::new(Kind::Refused, code, args)
    };
    let Some(home) = host.home.as_deref().filter(|home| home.is_absolute()) else {
        return Err(refused("your home folder is unknown".into()));
    };
    let places = collect(host, home, &real, purpose, root)?;
    if let Some(reason) = verdict(&real, kind, purpose, &places) {
        return Err(refused(reason));
    }
    for (link, _) in passed.iter().filter(|(_, is_link)| *is_link) {
        if sandboxed(link, host.roots.iter().map(PathBuf::as_path).chain(root))? {
            let link = encode_path(link);
            let reason = format!("a link inside a sandbox leads there: {link}");
            return Err(refused(reason));
        }
    }
    if matches!(purpose, Purpose::TakeOut | Purpose::SandboxRoot) && kind != Type::Folder {
        let args = vec![("path", encode_path(&typed))];
        return Err(Error::new(Kind::Refused, "not_a_folder", args));
    }
    if init {
        let near = sandboxes(&real, host.roots.iter().map(PathBuf::as_path))?;
        let hit = |place: &&Place| place.reason(&real, kind, purpose).is_some();
        if let Some(place) = near.iter().find(hit) {
            let args = vec![
                ("folder", encode_path(&real)),
                ("root", encode_path(&place.path)),
            ];
            return Err(Error::new(Kind::Refused, "nested_root", args));
        }
    }
    Ok(real)
}

/// True if `folder` is, lies in or contains one of `roots` or a folder with `.crcr` above it.
pub(crate) fn near_sandbox<'a>(
    folder: &Path,
    roots: impl Iterator<Item = &'a Path>,
) -> Result<bool> {
    let places = sandboxes(folder, roots)?;
    Ok(verdict(folder, Type::Folder, Purpose::Read, &places).is_some())
}

/// True if `link` lies strictly below a sandbox root: its programs chose where it leads.
fn sandboxed<'a>(link: &Path, roots: impl Iterator<Item = &'a Path>) -> Result<bool> {
    // From the parent: a look for `.crcr` below the link would follow it.
    let places = sandboxes(link.parent().unwrap_or(link), roots)?;
    Ok(places
        .iter()
        .any(|place| link != place.path && link.starts_with(&place.path)))
}

/// The first rule that fits, with the place that matched.
fn verdict(target: &Path, kind: Type, purpose: Purpose, places: &[Place]) -> Option<String> {
    let hit = |rules: RangeInclusive<u8>| {
        let mut places = places.iter().filter(|place| rules.contains(&place.rule));
        places.find_map(|place| {
            let reason = place.reason(target, kind, purpose)?;
            Some(format!("{reason}: {}", encode_path(&place.path)))
        })
    };
    let odd = || (kind == Type::Other).then(|| "it is neither a file nor a folder".into());
    hit(1..=4).or_else(odd).or_else(|| hit(6..=7))
}

/// The places that need no look at the disk.
fn fixed(host: &Host, home: &Path, purpose: Purpose) -> Vec<Place> {
    let mut places = Vec::new();
    let mut add = |rule, scope, path: PathBuf| places.push(Place { rule, scope, path });
    add(1, Scope::All, home.join(".config/crcr"));
    if let Some(config) = absolute(&host.config) {
        add(1, Scope::All, config.join("crcr"));
    }
    for folder in [&host.config, &host.data] {
        if let Some(folder) = absolute(folder) {
            add(3, Scope::All, folder.into());
        }
    }
    for folder in ["/dev", "/proc", "/sys", "/etc", "/boot", "/usr"] {
        add(4, Scope::All, folder.into());
    }
    add(4, Scope::Run, "/run".into());
    add(4, Scope::Temp, "/tmp".into());
    add(4, Scope::Temp, "/var/tmp".into());
    for path in &host.own {
        add(7, Scope::All, path.clone());
    }
    if starts_programs(purpose) {
        add(6, Scope::All, home.join("bin"));
        // An empty or relative part means another folder at each call.
        let path = host.path.as_deref().unwrap_or_default();
        for folder in std::env::split_paths(path).filter(|folder| folder.is_absolute()) {
            add(6, Scope::All, folder);
        }
        add(6, Scope::Desktop, home.join("Desktop"));
        add(6, Scope::Desktop, home.join("Templates"));
    }
    places
}

fn starts_programs(purpose: Purpose) -> bool {
    matches!(purpose, Purpose::Write | Purpose::SandboxRoot)
}

/// Every place as written and resolved, with the links on the way, in the order of the rules.
fn collect(
    host: &Host,
    home: &Path,
    target: &Path,
    purpose: Purpose,
    root: Option<&Path>,
) -> Result<Vec<Place>> {
    let mut places = fixed(host, home, purpose);
    let mut hide = |path| {
        places.push(Place {
            rule: 3,
            scope: Scope::All,
            path,
        })
    };
    // A hidden name of the target counts even if nothing is there.
    for home in [Some(home.into()), follow(home)?.0].iter().flatten() {
        let first = target.strip_prefix(home).ok();
        if let Some(name) = first.and_then(|rest| rest.iter().next())
            && name.as_bytes().starts_with(b".")
        {
            hide(home.join(name));
        }
    }
    let unread = |error| io_failed(home, error);
    for entry in std::fs::read_dir(home).map_err(unread)? {
        let name = entry.map_err(unread)?.file_name();
        if name.as_bytes().starts_with(b".") {
            hide(home.join(name));
        }
    }
    if starts_programs(purpose) {
        let config = absolute(&host.config).map_or_else(|| home.join(".config"), PathBuf::from);
        let file = config.join("user-dirs.dirs");
        let bytes = match read_small(&file) {
            Err(error) if gone(&error) || endless(&error) => vec![],
            other => other.map_err(|error| io_failed(&file, error))?,
        };
        hide(file);
        places.extend(user_dirs(&bytes, home).into_iter().map(|path| Place {
            rule: 6,
            scope: Scope::Desktop,
            path,
        }));
    }
    let mut all = Vec::new();
    for place in places {
        let (real, links) = follow(&place.path)?;
        let real = real.map(|path| Place { path, ..place });
        if starts_programs(purpose) {
            let scope = Scope::Link;
            all.extend(links.into_iter().map(|(path, _)| Place {
                path,
                scope,
                ..place
            }));
        }
        all.push(place);
        all.extend(real);
    }
    if purpose != Purpose::SandboxRoot {
        let roots = host.roots.iter().map(PathBuf::as_path).chain(root);
        all.extend(sandboxes(target, roots)?);
    }
    all.sort_by_key(|place| place.rule);
    Ok(all)
}

/// Sandboxes above `target`, outermost first, then `roots`, whether they exist or not.
fn sandboxes<'a>(target: &Path, roots: impl Iterator<Item = &'a Path>) -> Result<Vec<Place>> {
    let mut found = Vec::new();
    for folder in target.ancestors() {
        let marker = folder.join(".crcr");
        if folder.file_name() == Some(OsStr::new(".crcr")) {
            found.extend(folder.parent().map(PathBuf::from));
            continue;
        }
        match std::fs::symlink_metadata(&marker) {
            Ok(_) => found.push(folder.into()),
            Err(error) if gone(&error) => {}
            Err(error) => return Err(io_failed(&marker, error)),
        }
    }
    found.reverse();
    for root in roots {
        found.push(root.into());
        found.extend(follow(root)?.0);
    }
    let place = |path| Place {
        rule: 2,
        scope: Scope::All,
        path,
    };
    Ok(found.into_iter().map(place).collect())
}

fn absolute(path: &Option<PathBuf>) -> Option<&Path> {
    path.as_deref().filter(|path| path.is_absolute())
}

#[cfg(test)]
pub(crate) mod tests;
