//! The line `copy` (ADR-0002 3.5): which `crcr` this is, and whether it starts anything.
use super::checks::{Check, State};
use crate::error::{Error, Result, Warning};
use crate::names::encode_path;
use crate::store::grants;
use std::path::{Path, PathBuf};

/// The known sandboxes, and whether a newer `crcr` wrote a settings file. Other damage is refused.
pub(super) fn settings(
    access: Result<()>,
    known: Result<Vec<PathBuf>>,
) -> Result<(Vec<PathBuf>, bool)> {
    let mut old = false;
    let mut newer = |error: Error| {
        if !grants::newer(&error) {
            return Err(error);
        }
        old = true;
        Ok(())
    };
    access.or_else(&mut newer)?;
    let roots = known.or_else(|error| newer(error).map(|()| vec![]))?;
    Ok((if old { vec![] } else { roots }, old))
}

/// `refused`: the answer of `own_place`.
pub(super) fn check(old: bool, refused: Option<Error>) -> Check {
    let exe = std::env::current_exe().unwrap_or_default();
    let folder = grants::folder("access.toml").unwrap_or_default();
    line(&exe, &folder, old, refused)
}

/// `folder`: where the settings are.
pub(super) fn line(exe: &Path, folder: &Path, old: bool, refused: Option<Error>) -> Check {
    let version = include_str!("../../VERSION").trim().to_string();
    let mut args = vec![("version", version), ("path", encode_path(exe))];
    let code = if exe.starts_with("/usr") {
        "copy_installed"
    } else {
        args.push(("folder", encode_path(folder)));
        "copy_portable"
    };
    let mut check = Check::new("copy", State::Ok);
    check.lost.push(Warning { code, args });
    if old {
        let (code, args) = ("copy_old", vec![]);
        check.lost.push(Warning { code, args });
    }
    check.lost.extend(refused.map(|error| Warning {
        code: error.code,
        args: error.args,
    }));
    if check.lost.len() > 1 {
        check.state = State::Blocked;
    }
    check
}
