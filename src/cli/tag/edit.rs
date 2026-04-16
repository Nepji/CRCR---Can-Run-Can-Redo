//! What the changing commands share: naming a folder, the locks, listing a folder, the warnings.

use crate::cli::out::Out;
use crate::error::{Args, Error, Kind, Result, Warning};
use crate::names::{decode, encode_path};
use crate::policy::forbidden::{io_failed, typed, unresolved};
use crate::policy::unit::{self, Root};
use crate::store::atomic;
use crate::store::grants::{self, Grant};
use crate::store::identity::Identity;
use crate::store::known;
use crate::store::lock::{self, Hold, Lock};
use crate::store::tags::{self, Entry, Limit, Tags};
use crate::texts;
use rustix::fs::{Mode, OFlags, ResolveFlags, fstat, open, openat2};
use rustix::io::Errno;
use serde_json::json;
use std::ffi::OsString;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
use std::slice;

const MAX_FOLDERS: usize = 500;

pub fn refused(code: &'static str, args: Args) -> Error {
    Error::new(Kind::Refused, code, args)
}

/// For an error after an earlier write: "refused" would mean that nothing changed.
pub fn failed(error: Error) -> Error {
    Error {
        kind: Kind::Failed,
        ..error
    }
}

pub fn none() -> String {
    texts::text(texts::lang(), "label_none", &vec![])
}

pub fn access_exists(folder: &Path, grant: &Grant) -> Error {
    let args = vec![
        ("folder", encode_path(folder)),
        ("path", grant.path.clone()),
    ];
    refused("access_exists", args)
}

/// The full path of a `%XX` text, relative or absolute.
pub fn decoded(text: &str) -> PathBuf {
    OsString::from_vec(decode(text).unwrap_or_default()).into()
}

pub fn full(root: &Root, entry: &Entry) -> PathBuf {
    // Normalised, as `join(".")` leaves a dot.
    root.path.join(decoded(&entry.path)).components().collect()
}

pub fn same(now: &Identity, entry: &Entry) -> bool {
    (&now.ino, &now.btime, &now.fsid) == (&entry.ino, &entry.btime, &entry.fsid)
}

/// The listed folder whose `untag` removes the grant.
pub fn owner(root: &Root, grant: &Grant) -> Result<Option<PathBuf>> {
    for entry in &root.tags.entries {
        if !unit::grants_of(root, entry, slice::from_ref(grant))?.is_empty() {
            return Ok(Some(full(root, entry)));
        }
    }
    Ok(None)
}

/// Takes a root's `lock`; the folder is where `running` lies.
pub fn lock(root: BorrowedFd<'_>) -> Result<(OwnedFd, Lock)> {
    let path = lock::runtime(root)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let runtime = open(&path, flags, Mode::empty()).map_err(|error| io_failed(&path, error))?;
    let lock = lock::lock(runtime.as_fd())?;
    Ok((runtime, lock))
}

/// Takes the `lock` of a root and finds the root again under it.
pub fn locked(first: Root) -> Result<(Root, OwnedFd, Lock)> {
    let (runtime, lock) = lock(first.dir.as_fd())?;
    let place = |root: &Root| {
        let stat = fstat(&root.dir).map_err(|error| io_failed(&root.path, error))?;
        Ok((root.path.clone(), stat.st_dev, stat.st_ino))
    };
    let root = unit::find_root(&first.path)?;
    if place(&root)? != place(&first)? {
        return Err(refused("busy", vec![]));
    }
    Ok((root, runtime, lock))
}

/// `Identity::read` with the real path in its errors.
pub fn identity(dir: &OwnedFd, folder: &Path) -> Result<Identity> {
    Identity::read(dir.as_fd()).map_err(|mut error| {
        for (place, value) in &mut error.args {
            if matches!(*place, "folder" | "path") {
                *value = encode_path(folder);
            }
        }
        error
    })
}

/// The identity of a folder of the sandbox; None if it is gone, no folder, or behind a link.
pub fn look(root: &Root, folder: &Path) -> Result<Option<Identity>> {
    let name = folder.strip_prefix(&root.path);
    let name = name.map_err(|_| refused("not_in_sandbox", vec![]))?;
    // An empty path is an error for the kernel.
    let name = Path::new(".").join(name);
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut tries = 1;
    loop {
        match openat2(&root.dir, &name, flags, Mode::empty(), resolve) {
            Ok(dir) => return identity(&dir, folder).map(Some),
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            Err(Errno::AGAIN) if tries < 32 => tries += 1,
            Err(error) => return Err(io_failed(folder, error)),
        }
    }
}

/// Refuses an entry that would bring a grant of another entry to life. `root` is still unchanged.
pub fn guard(folder: &Path, entry: &Entry, grants: &[Grant], root: Option<&Root>) -> Result<()> {
    let text = encode_path(folder);
    let here = |grant: &&Grant| {
        grant.folder == text
            && grant.id != entry.id
            && (&grant.ino, &grant.btime, &grant.fsid) == (&entry.ino, &entry.btime, &entry.fsid)
    };
    let Some(grant) = grants.iter().find(here) else {
        return Ok(());
    };
    let owner = root.map(|root| owner(root, grant)).transpose()?.flatten();
    Err(access_exists(owner.as_deref().unwrap_or(folder), grant))
}

pub fn fits(root: &Path, tags: &Tags) -> Result<()> {
    let count = unit::folders(tags).len();
    if count <= MAX_FOLDERS {
        return Ok(());
    }
    let args = vec![
        ("root", encode_path(root)),
        ("n", count.to_string()),
        ("max", MAX_FOLDERS.to_string()),
    ];
    Err(refused("too_many_folders", args))
}

/// Resolves an existing folder.
pub fn folder(path: &Path) -> Result<PathBuf> {
    let path = typed(path);
    let real = std::fs::canonicalize(&path).map_err(|error| unresolved(&path, error))?;
    let meta = std::fs::metadata(&real).map_err(|error| unresolved(&path, error))?;
    if !meta.is_dir() {
        let args = vec![("path", encode_path(&path))];
        return Err(refused("not_a_folder", args));
    }
    Ok(real)
}

/// An existing folder and a session on its sandbox.
pub fn existing(path: &Path) -> Result<(PathBuf, Session)> {
    let real = folder(path)?;
    let session = Session::open(unit::find_root(&real)?)?;
    Ok((real, session))
}

/// A folder that may be gone: the first listed one with this name, seen from the shallowest parent.
/// So a link in place of a listed folder never stands for its target.
pub fn named(path: &Path) -> Result<(PathBuf, Option<Root>)> {
    let path = typed(path);
    let mut ways: Vec<&Path> = path.ancestors().collect();
    ways.reverse();
    let mut last = (path.clone(), false, None);
    for way in ways {
        let real = match std::fs::canonicalize(way) {
            Ok(real) => real,
            Err(error) => match Errno::from_io_error(&error) {
                Some(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => break,
                _ => return Err(unresolved(way, error)),
            },
        };
        let rest = path.strip_prefix(way).unwrap_or(Path::new(""));
        let up = rest.components().any(|part| part == Component::ParentDir);
        let name: PathBuf = real.join(rest).components().collect();
        let root = match unit::find_root(&real) {
            _ if up => None,
            Ok(root) => Some(root),
            Err(error) if error.code == "not_in_sandbox" => None,
            Err(error) => return Err(error),
        };
        let listed = |root: &Root| root.tags.entries.iter().any(|e| full(root, e) == name);
        if root.as_ref().is_some_and(listed) {
            return Ok((name, root));
        }
        last = (name, up, root);
    }
    let (name, up, root) = last;
    if up {
        let args = vec![("path", encode_path(&path))];
        return Err(refused("not_found", args));
    }
    Ok((name, root))
}

/// What a change can take away from others, relative to the root.
struct Survey {
    /// Not visible to the other units.
    hidden: Vec<PathBuf>,
    /// Without internet, but readable for units that have it. A lost folder has nothing to read.
    exposed: Vec<PathBuf>,
}

fn survey(root: &Root, grants: &[Grant]) -> Result<Survey> {
    let mut hidden = unit::flagged(root, grants)?;
    let mut exposed = Vec::new();
    for entry in &root.tags.entries {
        let folder = full(root, entry);
        let unit = unit::unit(root, &folder, grants)?;
        let has = |limit| unit.limits.iter().any(|active| active.limit == limit);
        if has(Limit::NoShare) && !hidden.contains(&unit.folder) {
            hidden.push(unit.folder.clone());
        }
        if has(Limit::NoNet) && !hidden.contains(&unit.folder) && look(root, &folder)?.is_some() {
            exposed.push(unit.folder);
        }
    }
    // Then no unit has internet.
    if exposed.iter().any(|folder| folder == Path::new(".")) {
        exposed.clear();
    }
    hidden.sort();
    Ok(Survey { hidden, exposed })
}

/// One changing command: holds the root's `lock` until dropped.
pub struct Session {
    pub root: Root,
    pub grants: Result<Vec<Grant>>,
    /// Whether programs that run now miss something: `applies_next`.
    pub changed: bool,
    runtime: OwnedFd,
    _lock: Lock,
    held: Option<Lock>,
    before: Option<Survey>,
    warnings: Vec<Warning>,
}

impl Session {
    pub fn open(first: Root) -> Result<Session> {
        let (root, runtime, lock) = locked(first)?;
        let grants = grants::load();
        let known = grants.as_ref().ok();
        let before = known.and_then(|grants| survey(&root, grants).ok());
        Ok(Session {
            root,
            grants,
            changed: false,
            runtime,
            _lock: lock,
            held: None,
            before,
            warnings: vec![],
        })
    }

    pub fn find(&self, folder: &Path) -> Option<usize> {
        let mut entries = self.root.tags.entries.iter();
        entries.position(|entry| full(&self.root, entry) == folder)
    }

    /// No program may run from here on. With `folder`: because it enters or leaves the list.
    pub fn hold(&mut self, folder: Option<&Path>) -> Result<()> {
        if self.held.is_none()
            && let Some(held) = lock::running(self.runtime.as_fd(), Hold::Exclusive)?
        {
            crate::launch::keeper::wait_gone(self.runtime.as_fd(), None)?;
            self.held = Some(held);
        }
        if self.held.is_some() {
            return Ok(());
        }
        let mut args = vec![
            ("programs", "crcr".into()),
            ("root", encode_path(&self.root.path)),
        ];
        let code = folder.map_or("running", |folder| {
            args.push(("folder", encode_path(folder)));
            "list_running"
        });
        Err(refused(code, args))
    }

    /// The entry of a folder, listed now if it was not.
    pub fn add(&mut self, folder: &Path) -> Result<usize> {
        if let Some(at) = self.find(folder) {
            return Ok(at);
        }
        // Programs could swap the folder while it is looked at.
        self.hold(Some(folder))?;
        let grants = self.grants.clone()?;
        let parent = unit::unit(&self.root, folder, &grants)?.folder;
        let parent: PathBuf = self.root.path.join(parent).components().collect();
        let gone = || refused("not_found", vec![("path", encode_path(folder))]);
        let now = look(&self.root, folder)?.ok_or_else(gone)?;
        let path = folder.strip_prefix(&self.root.path).unwrap_or(folder);
        let entry = Entry {
            id: atomic::random().map_err(|error| io_failed(Path::new("/dev/urandom"), error))?,
            path: encode_path(path),
            ino: now.ino,
            btime: now.btime,
            fsid: now.fsid,
            tags: vec![],
            engine_windows: None,
        };
        guard(folder, &entry, &grants, Some(&self.root))?;
        self.root.tags.entries.push(entry);
        fits(&self.root.path, &self.root.tags)?;
        let folder = ("folder", encode_path(folder));
        self.warn(
            "new_unit",
            vec![folder.clone(), ("parent", encode_path(&parent))],
        );
        self.warn("replace_risk", vec![folder]);
        Ok(self.root.tags.entries.len() - 1)
    }

    /// Call it with the new `root.tags` and `grants`, before the first write.
    pub fn settle(&mut self) -> Result<()> {
        let grants = self.grants.as_ref().ok();
        let after = grants.and_then(|grants| survey(&self.root, grants).ok());
        self.changed = true;
        let (Some(before), Some(after)) = (self.before.take(), after) else {
            return self.hold(None);
        };
        if before.hidden != after.hidden {
            self.hold(None)?;
        }
        let new = |folder: &&PathBuf| !before.exposed.contains(folder);
        let new: Vec<&PathBuf> = after.exposed.iter().filter(new).collect();
        for folder in &new {
            let above = |other: &&PathBuf| other != folder && folder.starts_with(other);
            if !new.iter().any(above) {
                let folder = encode_path(&self.root.path.join(folder));
                self.warn("no_net_readable", vec![("folder", folder)]);
            }
        }
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        tags::save(self.root.dir.as_fd(), &self.root.tags)
    }

    /// For repair commands: an unreadable `sandboxes.toml` must not stop them.
    pub fn remember(&mut self) {
        if let Err(error) = known::add(&self.root.path) {
            self.warn(error.code, error.args);
        }
    }

    /// Printed by `close`, after the last write.
    pub fn warn(&mut self, code: &'static str, args: Args) {
        self.warnings.push(Warning { code, args });
    }

    pub fn close(mut self, out: &mut Out, done: &[(&'static str, Args)]) {
        for (code, args) in done {
            out.line(code, args);
        }
        let running = || lock::running(self.runtime.as_fd(), Hold::Exclusive);
        if self.changed && self.held.is_none() && matches!(running(), Ok(None)) {
            let root = encode_path(&self.root.path);
            self.warn("applies_next", vec![("root", root)]);
        }
        for warning in &self.warnings {
            out.warning(warning);
        }
    }

    pub fn finish(
        self,
        out: &mut Out,
        command: &str,
        code: &'static str,
        args: Args,
    ) -> Result<u8> {
        self.close(out, &[(code, args)]);
        out.result(command, json!({}));
        Ok(0)
    }
}
