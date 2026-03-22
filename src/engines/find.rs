//! Finds the installed engines, ADR 2.7. What cannot be read is not installed.

use super::{Engine, Installed};
use crate::error::Result;
use crate::names::decode;
use crate::policy::forbidden::{Host, Purpose, check_in, near_sandbox, read_small};
use crate::store::grants::{self, Grant, Mode};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Where to look, and what a sandbox could change.
pub(super) struct Places {
    pub wine: PathBuf,
    pub usr: PathBuf,
    pub tools: PathBuf,
    pub host: Host,
    pub grants: Vec<Grant>,
}

impl Places {
    pub fn load() -> Result<Places> {
        Ok(Places {
            wine: "/usr/bin/wine".into(),
            usr: "/usr".into(),
            tools: "/usr/share/steam/compatibilitytools.d".into(),
            host: Host::load(true)?,
            grants: grants::load()?,
        })
    }

    /// False if a sandboxed program could replace the engine that another unit runs.
    fn safe(&self, folder: &Path) -> bool {
        let writable = self.grants.iter().filter(|grant| grant.mode == Mode::Rw);
        let targets: Vec<PathBuf> = writable
            .filter_map(|grant| decode(&grant.path))
            .map(|bytes| OsString::from_vec(bytes).into())
            .collect();
        let near = near_sandbox(
            folder,
            self.host.roots.iter().chain(&targets).map(PathBuf::as_path),
        );
        near == Ok(false)
    }
}

pub(super) fn installed_in(places: &Places) -> Vec<Installed> {
    let mut all: Vec<Installed> = wine(places).into_iter().collect();
    protons(places, &mut all);
    all
}

fn wine(places: &Places) -> Option<Installed> {
    let file = places.wine.canonicalize().ok()?;
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    let mut folder = places.usr.clone();
    if !file.starts_with(&folder) {
        let own = file.parent()?;
        folder = match own.file_name() {
            Some(name) if name == "bin" => own.parent()?.into(),
            _ => own.into(),
        };
        // It gets mounted into every sandbox.
        check_in(&folder, Purpose::Read, None, &places.host, || {}).ok()?;
        if !places.safe(&folder) {
            return None;
        }
    }
    Some(Installed {
        engine: Engine::Wine,
        folder,
    })
}

fn protons(places: &Places, all: &mut Vec<Installed>) {
    let mut steam: Vec<PathBuf> = Vec::new();
    let home = places.host.home.iter().filter(|home| home.is_absolute());
    for home in home {
        for name in [".steam/root", ".steam/steam", ".local/share/Steam"] {
            if let Ok(folder) = home.join(name).canonicalize()
                && !steam.contains(&folder)
            {
                steam.push(folder);
            }
        }
    }
    for folder in &steam {
        search(places, &folder.join("compatibilitytools.d"), "", all);
    }
    search(places, &places.tools, "", all);
    for folder in &steam {
        let list = read_small(&folder.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        for library in [folder.clone()].into_iter().chain(libraries(&list)) {
            search(places, &library.join("steamapps/common"), "Proton", all);
        }
    }
}

/// Adds the Proton folders in `place`, sorted by bytes; a name that is already there stays.
fn search(places: &Places, place: &Path, start: &str, all: &mut Vec<Installed>) {
    let entries = std::fs::read_dir(place).into_iter().flatten().flatten();
    // `tags.toml` could not name one that is not UTF-8.
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(start))
        .collect();
    names.sort();
    for name in names {
        let Ok(folder) = place.join(&name).canonicalize() else {
            continue;
        };
        let holds = |file| {
            let meta = folder.join(file).symlink_metadata();
            meta.is_ok_and(|meta| meta.is_file())
        };
        let engine = Engine::Proton(name);
        if holds("proton")
            && holds("toolmanifest.vdf")
            && all.iter().all(|one| one.engine != engine)
            && places.safe(&folder)
        {
            all.push(Installed { engine, folder });
        }
    }
}

/// The `"path"` values of `libraryfolders.vdf`; a line of another form is skipped.
pub(super) fn libraries(bytes: &[u8]) -> Vec<PathBuf> {
    let path = |line: &[u8]| {
        let [key, value] = words(line)?.try_into().ok()?;
        let path = PathBuf::from(OsString::from_vec(value));
        (key == b"path" && path.is_absolute()).then_some(path)
    };
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(path)
        .collect()
}

/// Quoted words with `\\` and `\"` as the only escapes; None for anything else.
fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut bytes = line.iter();
    while let Some(byte) = bytes.next() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if *byte != b'"' {
            return None;
        }
        let mut word = Vec::new();
        loop {
            match bytes.next()? {
                b'"' => break,
                b'\\' => word.push(*bytes.next().filter(|byte| matches!(byte, b'\\' | b'"'))?),
                byte => word.push(*byte),
            }
        }
        words.push(word);
    }
    Some(words)
}
