use super::atomic::{self, Bad, Check, io_failed};
use super::lock::take;
use super::tags::{check_id, check_identity, plain};
use crate::error::{Error, Kind, Result};
use crate::names::{decode, encode_path};
use rustix::fs::CWD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Ro,
    Rw,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub folder: String,
    pub id: String,
    pub ino: String,
    pub btime: String,
    pub fsid: String,
    pub flag: String,
    pub path: String,
    pub mode: Mode,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    schema: u32,
    #[serde(default, rename = "grant")]
    grants: Vec<Grant>,
}

const FILE: &str = "access.toml";

pub fn load() -> Result<Vec<Grant>> {
    load_in(&folder(FILE)?)
}

/// The paths that some sandbox may change.
pub fn writable(grants: &[Grant]) -> Vec<PathBuf> {
    let writable = grants.iter().filter(|grant| grant.mode == Mode::Rw);
    writable
        .filter_map(|grant| decode(&grant.path))
        .map(|bytes| OsString::from_vec(bytes).into())
        .collect()
}

/// True for the refusal of a settings file that a newer `crcr` wrote.
pub fn newer(error: &Error) -> bool {
    let cause = error.detail.as_deref();
    cause.is_some_and(|cause| cause.ends_with(atomic::NEWER))
}

/// Reads, changes and writes under the lock of ADR 3.2.
pub fn change(change: impl FnOnce(&mut Vec<Grant>)) -> Result<()> {
    change_in(&folder(FILE)?, change)
}

fn load_in(config: &Path) -> Result<Vec<Grant>> {
    let file = load_file(config, FILE, check)?;
    Ok(file.map(|access| access.grants).unwrap_or_default())
}

pub(super) fn change_in(config: &Path, change: impl FnOnce(&mut Vec<Grant>)) -> Result<()> {
    change_file(config, FILE, check, |old| {
        let mut access = old.unwrap_or(Access {
            schema: 1,
            grants: vec![],
        });
        change(&mut access.grants);
        Some(access)
    })
}

fn check(access: &Access) -> Check {
    let mut folders = BTreeSet::new();
    for grant in &access.grants {
        check_absolute(&grant.folder)?;
        check_absolute(&grant.path)?;
        check_id(&grant.id)?;
        check_identity(&grant.ino, &grant.btime, &grant.fsid)?;
        if grant.flag != "allow-path" {
            return Err(format!("'{}' is not a flag", grant.flag));
        }
        if !folders.insert(&grant.folder) {
            return Err(format!("two grants for '{}'", grant.folder));
        }
    }
    Ok(())
}

/// An absolute path in `%XX` form, `/` alone excluded.
pub(super) fn check_absolute(text: &str) -> Check {
    match decode(text).as_deref() {
        Some([b'/', rest @ ..]) if plain(rest) => Ok(()),
        _ => Err(format!("'{text}' is not an absolute path")),
    }
}

/// The folder of the user files; `name` is the file to blame.
pub(crate) fn folder(name: &str) -> Result<PathBuf> {
    folder_in(std::env::var_os("XDG_CONFIG_HOME"), std::env::home_dir())
        .ok_or_else(|| invalid(&Path::new("~/.config/crcr").join(name), "no home folder"))
}

fn folder_in(xdg: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    let set = xdg.map(PathBuf::from).filter(|path| path.is_absolute());
    let fallback = || Some(home.filter(|path| path.is_absolute())?.join(".config"));
    Some(set.or_else(fallback)?.join("crcr"))
}

fn invalid(file: &Path, cause: impl ToString) -> Error {
    let args = vec![("file", encode_path(file))];
    Error::new(Kind::Refused, "access_invalid", args).because(cause)
}

fn open(config: &Path) -> Check<OwnedFd, Bad> {
    atomic::open_dir(CWD, config, "the crcr folder")
}

fn read<T: DeserializeOwned>(
    dir: BorrowedFd<'_>,
    file: &Path,
    name: &str,
    check: fn(&T) -> Check,
) -> Result<Option<T>> {
    let bytes = match atomic::read(dir, name) {
        Ok(bytes) => bytes,
        Err(Bad::Missing) => return Ok(None),
        Err(Bad::Problem(problem)) => return Err(invalid(file, problem)),
    };
    atomic::parse_settings(&bytes)
        .and_then(|value| check(&value).map(|()| Some(value)))
        .map_err(|problem| invalid(file, problem))
}

/// None if there is no file; creates nothing.
pub(super) fn load_file<T: DeserializeOwned>(
    config: &Path,
    name: &str,
    check: fn(&T) -> Check,
) -> Result<Option<T>> {
    let file = config.join(name);
    match open(config) {
        Ok(dir) => read(dir.as_fd(), &file, name, check),
        Err(Bad::Missing) => Ok(None),
        Err(Bad::Problem(problem)) => Err(invalid(&file, problem)),
    }
}

/// Holds `.lock` from reading to renaming. `edit` returns None to write nothing.
pub(super) fn change_file<T: Serialize + DeserializeOwned>(
    config: &Path,
    name: &str,
    check: fn(&T) -> Check,
    edit: impl FnOnce(Option<T>) -> Option<T>,
) -> Result<()> {
    let file = config.join(name);
    let made = DirBuilder::new().recursive(true).mode(0o700).create(config);
    // What is in the way is judged by `open`; `made` matters only if nothing is there.
    let dir = open(config).map_err(|bad| match (bad, made) {
        (Bad::Problem(problem), _) => invalid(&file, problem),
        (Bad::Missing, Err(error)) => io_failed(config, error),
        (Bad::Missing, Ok(())) => io_failed(config, "the folder is gone"),
    })?;
    let _lock = take(dir.as_fd(), ".lock", Duration::from_secs(20))?;
    let Some(value) = edit(read(dir.as_fd(), &file, name, check)?) else {
        return Ok(());
    };
    let text = check(&value)
        .and_then(|()| atomic::compose(&value))
        .map_err(|problem| invalid(&file, problem))?;
    atomic::write(dir.as_fd(), name, text.as_bytes())
}

#[cfg(test)]
mod tests;
