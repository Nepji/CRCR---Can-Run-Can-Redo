//! `handler.toml` (ADR 3.1): the programs that opened Windows files before, and what `on` created.
use super::atomic::Check;
use super::grants::{change_file, check_absolute, load_file};
use crate::error::{Error, Result};
use crate::names::is_unsafe;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Our own entry; never a previous handler.
pub const ENTRY: &str = "crcr-exe.desktop";
const FILE: &str = "handler.toml";

#[derive(Serialize, Deserialize, Default, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Handler {
    pub schema: u32,
    /// Type to desktop file name.
    #[serde(default)]
    pub previous: BTreeMap<String, String>,
    /// Files and folders that `on` made, in `%XX` form.
    #[serde(default)]
    pub created: Vec<String>,
}

/// A name that may be kept and looked for in the `applications` folders.
pub fn other_entry(name: &str) -> bool {
    name.ends_with(".desktop") && name != ENTRY && !name.contains('/') && !name.contains(is_unsafe)
}

/// `config` is the folder of the user files of crcr.
pub fn load(config: &Path) -> Result<Option<Handler>> {
    load_file(config, FILE, check).map_err(plain)
}

pub fn save(config: &Path, new: Handler) -> Result<()> {
    change_file(config, FILE, check, |old| {
        (old.as_ref() != Some(&new)).then_some(new)
    })
    .map_err(plain)
}

/// `access_invalid` says that launches are blocked, which is not true of this file.
fn plain(error: Error) -> Error {
    if error.code != "access_invalid" {
        return error;
    }
    let cause = error.detail.unwrap_or_default();
    let path = error.args.into_iter().next().map(|(_, file)| file);
    let args = vec![("path", path.unwrap_or_default()), ("reason", cause)];
    Error::new(crate::error::Kind::Failed, "io_failed", args)
}

fn check(handler: &Handler) -> Check {
    let mut names = handler.previous.values();
    if let Some(name) = names.find(|name| !other_entry(name)) {
        return Err(format!("'{name}' cannot be a previous handler"));
    }
    let mut made = handler.created.iter();
    made.try_for_each(|path| check_absolute(path))
}
