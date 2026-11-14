//! One launch, decided completely (ADR 2.3, 3.4). Nothing is started or written here.

use super::args::open;
use super::copies;
use super::protocol::Access;
use super::view;
use crate::engines::{self, Engine, Installed, Parts, wine};
use crate::error::{Error, Kind, Result, Warning};
use crate::names::{decode, encode, encode_path};
use crate::policy::forbidden::{self, Purpose, io_failed, typed, unresolved};
use crate::policy::unit::{self, Active, Root, Unit};
use crate::store::grants::{self, Grant, Mode};
use crate::store::known;
use crate::store::tags::{Limit, Tags};
use rustix::fs::{CWD, OFlags};
use rustix::io::Errno;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
mod show;

#[derive(Debug, Clone)]
pub struct Request {
    /// The program; with `on_c` the folder whose unit is meant.
    pub file: PathBuf,
    /// A program on the unit's drive C:, as typed. Nothing on the host resolves it.
    pub on_c: Option<OsString>,
    pub args: Vec<OsString>,
    pub engine: Option<String>,
    pub once: bool,
    /// `crcr open`: no network, no sound, throwaway home.
    pub viewer: bool,
    /// The `expect` of the plan that was shown; another plan is refused.
    pub expect: Option<String>,
}

impl Request {
    /// What the user wants to start.
    pub fn program(&self) -> &Path {
        self.on_c.as_ref().map_or(&self.file, Path::new)
    }
}

#[derive(Debug)]
pub struct Plan {
    pub request: Request,
    pub root: Root,
    pub unit: Unit,
    /// The answer of `unit::flagged`.
    pub flagged: Vec<PathBuf>,
    pub engine: Installed,
    pub warnings: Vec<Warning>,
}

impl Plan {
    /// `path` and `inside` in `%XX`, `mode` as mounted.
    pub fn access(&self) -> Option<Access> {
        let grant = self.unit.access.as_ref()?;
        let write = grant.mode == Mode::Rw && !self.request.once;
        Some(Access {
            path: grant.path.clone(),
            mode: if write { "rw" } else { "ro" }.into(),
            inside: encode(unit::inside(&target(grant)).as_bytes()),
        })
    }

    /// `request.file` as the program sees it.
    pub fn inside(&self) -> PathBuf {
        let file = &self.request.file;
        Path::new("/sandbox").join(file.strip_prefix(&self.root.path).unwrap_or(file))
    }

    /// The program as its engine gets it.
    pub fn engine_path(&self) -> PathBuf {
        let on_c = self.request.on_c.as_ref().map(PathBuf::from);
        on_c.unwrap_or_else(|| self.inside())
    }

    /// What the engine adds. A viewer is named by `args`: the file must never be what starts.
    pub fn parts(&self, first: bool) -> Result<Parts> {
        let request = &self.request;
        if request.viewer {
            return Ok(Parts {
                argv: request.args.clone(),
                needs_display: true,
                ..Parts::default()
            });
        }
        let (file, args) = (self.engine_path(), &request.args);
        engines::parts(&self.engine, &file, request.program(), args, first)
    }

    /// The working folder: that of the file, or the folder whose drive C: is meant; `/` for a viewer.
    pub fn cwd(&self) -> PathBuf {
        if self.request.viewer {
            return "/".into();
        }
        let inside = self.inside();
        let parent = inside.parent().filter(|_| self.request.on_c.is_none());
        // Without the `/` at the end that the root has.
        parent.unwrap_or(&inside).components().collect()
    }
}

/// Decides everything and starts nothing. For `--plan` and the viewer: a launch calls `make_in` under the root's lock.
pub fn make(mut request: Request) -> Result<Plan> {
    if request.viewer {
        return viewer(request, copies::data().as_deref());
    }
    request.file = resolved(&request.file)?;
    let grants = grants::load()?;
    // The refusal list needs it: a broken file stops every launch.
    known::load()?;
    let root = unit::find_root(&request.file)?;
    make_in(request, root, &grants)
}

/// `root` is the answer of `find_root` for the file. The caller holds its lock for a real launch.
pub fn make_in(request: Request, root: Root, grants: &[Grant]) -> Result<Plan> {
    if request.viewer {
        // Its rules are others, and `root` is not its folder.
        return make(request);
    }
    // Not part of `find_root`: the sandbox may have been moved into the tool's own place.
    forbidden::check_own(&root.path)?;
    let plan = decide(request, root, grants, forbidden::check, engines::choose)?;
    let expect = plan.request.expect.as_ref();
    if expect.is_some_and(|expect| *expect != plan.expect()) {
        return Err(Error::new(Kind::Refused, "plan_changed", vec![]));
    }
    Ok(plan)
}

fn decide(
    mut request: Request,
    root: Root,
    grants: &[Grant],
    forbid: impl Fn(&Path, Purpose, Option<&Path>) -> Result<PathBuf>,
    choose: impl Fn(&Path, Option<&str>, Option<&str>) -> Result<Installed>,
) -> Result<Plan> {
    request.file = resolved(&request.file)?;
    unit::check(&root, grants)?;
    let unit = unit::unit(&root, &request.file, grants)?;
    let flagged = unit::flagged(&root, grants)?;
    let mut warnings = unit.warnings.clone();
    if let Some(grant) = &unit.access {
        let purpose = match grant.mode {
            Mode::Ro => Purpose::Read,
            Mode::Rw => Purpose::Write,
        };
        let target = target(grant);
        let path = vec![("path", grant.path.clone())];
        if forbid(&target, purpose, Some(&root.path))? != target {
            return Err(Error::new(Kind::Refused, "access_moved", path));
        }
        if request.once && grant.mode == Mode::Rw {
            warnings.push(Warning {
                code: "once_read_only",
                args: path,
            });
        }
    }
    let (asked, set) = (request.engine.as_deref(), unit.engine_windows.as_deref());
    let folder: PathBuf = root.path.join(&unit.folder).components().collect();
    let engine = choose(request.program(), asked, set).map_err(|mut error| {
        if error.code == "engine_choice" {
            error.args.push(("folder", encode_path(&folder)));
        }
        error
    })?;
    if engine.engine == Engine::Wine && reserved(&engine.folder) {
        return Err(engine_missing(&engine.engine, &request, &unit));
    }
    if request.on_c.is_some() {
        installed_there(&root, &unit, &folder, &engine.engine)?;
    }
    view::walk(&root.tags, &flagged, &unit.folder, request.once).map_err(|mut error| {
        error.args.push(("root", encode_path(&root.path)));
        error
    })?;
    warnings.push(clipboard());
    Ok(Plan {
        request,
        root,
        unit,
        flagged,
        engine,
        warnings,
    })
}

/// Without a complete prefix nothing is on drive C: yet. A hint, no protection: programs can write it.
fn installed_there(root: &Root, unit: &Unit, folder: &Path, engine: &Engine) -> Result<()> {
    let prefix = match engine {
        Engine::Proton(_) => "proton",
        _ => "wine",
    };
    let marker = format!(".crcr/units/{}/{prefix}/{}", unit.id, wine::READY);
    match open(&root.dir, Path::new(&marker), OFlags::PATH) {
        Ok(_) => Ok(()),
        Err(Errno::NOENT) => {
            let args = vec![
                ("folder", encode_path(folder)),
                ("engine", engine_name(engine)),
            ];
            Err(Error::new(Kind::Refused, "no_drive_c", args))
        }
        Err(error) => Err(io_failed(&root.path.join(marker), error)),
    }
}

/// `data`: the user's data folder; the viewer's copies lie in `crcr/open/<id>/file`.
fn viewer(mut request: Request, data: Option<&Path>) -> Result<Plan> {
    request.file = resolved(&request.file)?;
    let file = &request.file;
    let folder = file.parent().filter(|_| file.is_file());
    let Some(folder) = folder.map(PathBuf::from) else {
        let args = vec![("path", encode_path(file))];
        return Err(Error::new(Kind::Refused, "not_a_file", args));
    };
    let flags = OFlags::PATH | OFlags::DIRECTORY;
    let dir = open(CWD, &folder, flags).map_err(|error| io_failed(&folder, error))?;
    let limit = Active {
        limit: Limit::NoNet,
        from: ".".into(),
        via: None,
    };
    Ok(Plan {
        unit: Unit {
            folder: ".".into(),
            // Empty for the user's own file: such a plan can be shown but not built.
            id: data
                .and_then(|data| copy_id(data, &folder))
                .unwrap_or_default(),
            limits: vec![limit],
            access: None,
            engine_windows: None,
            warnings: vec![],
        },
        root: Root {
            path: folder,
            dir,
            tags: Tags {
                schema: 1,
                tags: Default::default(),
                entries: vec![],
            },
        },
        flagged: vec![],
        engine: Installed {
            engine: Engine::Native,
            folder: PathBuf::new(),
        },
        warnings: vec![clipboard()],
        request,
    })
}

fn copy_id(data: &Path, folder: &Path) -> Option<String> {
    let copies = data.join("crcr/open").canonicalize().ok()?;
    let inner = folder.strip_prefix(copies).ok()?;
    let id = inner.parent()?.to_str()?;
    let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    let fits = id.len() == 32 && id.bytes().all(hex) && inner.ends_with("file");
    fits.then(|| id.into())
}

fn clipboard() -> Warning {
    Warning {
        code: "clipboard",
        args: vec![],
    }
}

/// The program is chosen by where the path leads, not by the name of a link.
fn resolved(file: &Path) -> Result<PathBuf> {
    let file = typed(file);
    std::fs::canonicalize(&file).map_err(|error| unresolved(&file, error))
}

/// Empty, and so refused everywhere, if the stored form is wrong.
pub(super) fn target(grant: &Grant) -> PathBuf {
    OsString::from_vec(decode(&grant.path).unwrap_or_default()).into()
}

pub(super) fn engine_name(engine: &Engine) -> String {
    match engine {
        Engine::Wine => "wine".into(),
        Engine::Proton(name) => format!("proton:{name}"),
        Engine::Native => "native".into(),
    }
}

/// A Wine mounted there would hide, or be hidden by, a place of the sandbox.
fn reserved(folder: &Path) -> bool {
    let places = [
        "/sandbox",
        "/home/user",
        "/prefix",
        "/proton",
        "/access",
        "/proc",
        "/dev",
        "/etc",
        "/sys",
        "/run/crcr",
    ];
    places
        .iter()
        .any(|place| folder.starts_with(place) || Path::new(place).starts_with(folder))
}

pub(super) fn engine_missing(engine: &Engine, request: &Request, unit: &Unit) -> Error {
    let source = if request.engine.is_some() {
        "--engine"
    } else if unit.engine_windows.is_some() {
        "tags.toml"
    } else {
        "default"
    };
    let args = vec![("engine", engine_name(engine)), ("source", source.into())];
    Error::new(Kind::Refused, "engine_missing", args)
}

#[cfg(test)]
pub(super) mod tests;
