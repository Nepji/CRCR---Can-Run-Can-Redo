use super::atomic::Check;
use super::grants::{change_file, check_absolute, folder, load_file};
use crate::error::Result;
use crate::names::{decode, encode_path};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sandboxes {
    schema: u32,
    roots: Vec<String>,
}

const FILE: &str = "sandboxes.toml";

pub fn load() -> Result<Vec<PathBuf>> {
    load_in(&folder(FILE)?)
}

/// Adds a resolved root; no entry is ever dropped, ADR 3.2.
pub fn add(root: &Path) -> Result<()> {
    add_in(&folder(FILE)?, root)
}

pub(super) fn load_in(config: &Path) -> Result<Vec<PathBuf>> {
    let file = load_file(config, FILE, check)?;
    let roots = file.map(|sandboxes| sandboxes.roots).unwrap_or_default();
    Ok(roots.iter().filter_map(|text| path(text)).collect())
}

pub(super) fn add_in(config: &Path, root: &Path) -> Result<()> {
    let added = encode_path(root);
    change_file(config, FILE, check, |old: Option<Sandboxes>| {
        let old = old.map(|sandboxes| sandboxes.roots).unwrap_or_default();
        // The set sorts by the bytes of the `%XX` text and drops doubles.
        let mut roots: BTreeSet<String> = old.iter().cloned().collect();
        roots.insert(added);
        let roots: Vec<String> = roots.into_iter().collect();
        (roots != old).then_some(Sandboxes { schema: 1, roots })
    })
}

fn check(sandboxes: &Sandboxes) -> Check {
    sandboxes
        .roots
        .iter()
        .try_for_each(|root| check_absolute(root))
}

fn path(text: &str) -> Option<PathBuf> {
    decode(text).map(|bytes| OsString::from_vec(bytes).into())
}

#[cfg(test)]
mod tests;
