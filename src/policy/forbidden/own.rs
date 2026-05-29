//! The tool's own place (ADR-0002 3.2): no program of a sandbox may change the `crcr` that restricts it.

use super::{Host, Purpose, check_in, follow, gone, io_failed, sandboxes};
use crate::error::{Error, Kind, Result};
use crate::names::{decode, encode_path};
use crate::store::grants::{self, Grant, Mode};
use crate::store::known;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// The places of this copy; empty below `/usr`.
pub(crate) fn own() -> Result<Vec<PathBuf>> {
    let exe = std::env::current_exe();
    let exe = exe.map_err(|error| io_failed(Path::new("/proc/self/exe"), error))?;
    Ok(places(&exe))
}

fn places(exe: &Path) -> Vec<PathBuf> {
    // `/usr` is closed by rule 4.
    let Some(folder) = exe.parent().filter(|_| !exe.starts_with("/usr")) else {
        return vec![];
    };
    let mut own: Vec<PathBuf> = ["crcr", "crcr-gui", "qt"]
        .map(|name| folder.join(name))
        .into();
    // A replaced file reads as `NAME (deleted)`, which is no place.
    let deleted = exe.as_os_str().as_bytes().ends_with(b" (deleted)");
    if !deleted && !own.iter().any(|path| path == exe) {
        own.insert(0, exe.into());
    }
    own
}

/// Rule 7 for the root of a launch, which `find_root` does not ask.
pub fn check_own(root: &Path) -> Result<()> {
    let host = Host {
        own: own()?,
        ..Host::load(false)?
    };
    check_in(root, Purpose::SandboxRoot, Some(root), &host, || {}).map(drop)
}

/// `own_place` if a file from `sandbox`, written as `new`, would be a place of this copy.
pub fn check_new(new: &Path, sandbox: &Path) -> Result<()> {
    check_new_in(&own()?, new, sandbox)
}

pub(super) fn check_new_in(own: &[PathBuf], new: &Path, sandbox: &Path) -> Result<()> {
    for path in own {
        // A dangling `qt` link names the place by its target.
        if path == new || follow(path)?.0.as_deref() == Some(new) {
            return Err(refused(path, encode_path(sandbox)));
        }
    }
    Ok(())
}

fn refused(path: &Path, folder: String) -> Error {
    let args = vec![("path", encode_path(path)), ("folder", folder)];
    Error::new(Kind::Refused, "own_place", args)
}

fn marked(root: &Path) -> bool {
    !matches!(std::fs::symlink_metadata(root.join(".crcr")), Err(error) if gone(&error))
}

/// `own_place` if programs of a sandbox could change this copy.
pub fn own_place() -> Result<()> {
    let own = own()?;
    if own.is_empty() {
        return Ok(());
    }
    // An unreadable file counts as empty: launches and access refuse it, and repair must go on.
    let roots = known::load().unwrap_or_default();
    let grants = grants::load().unwrap_or_default();
    own_place_in(&own, &roots, &grants)
}

pub(super) fn own_place_in(own: &[PathBuf], roots: &[PathBuf], grants: &[Grant]) -> Result<()> {
    // A sandbox that is gone counts neither as known nor with its grants.
    let roots = roots.iter().map(PathBuf::as_path);
    let roots: Vec<&Path> = roots.filter(|root| marked(root)).collect();
    let decoded = |text: &str| decode(text).map(|bytes| PathBuf::from(OsString::from_vec(bytes)));
    let write: Vec<(&Grant, PathBuf)> = grants
        .iter()
        .filter(|grant| grant.mode == Mode::Rw)
        .filter(|grant| decoded(&grant.folder).is_some_and(|folder| folder.ancestors().any(marked)))
        .filter_map(|grant| Some((grant, decoded(&grant.path)?)))
        .collect();
    for path in own {
        let (real, links) = follow(path)?;
        let ways = [Some(path.clone()), real].into_iter().flatten();
        let links = links.into_iter().map(|(link, _)| (link, true));
        for (way, link) in ways.map(|way| (way, false)).chain(links) {
            // A link counts only inside a folder that programs write; so does the place itself around one.
            let hit =
                |folder: &Path| way.starts_with(folder) || (!link && folder.starts_with(&way));
            let near = sandboxes(&way, roots.iter().copied())?;
            if let Some(place) = near.iter().find(|place| hit(&place.path)) {
                return Err(refused(path, encode_path(&place.path)));
            }
            for (grant, target) in &write {
                let near = sandboxes(&way, [target.as_path()].into_iter())?;
                if near.iter().any(|place| hit(&place.path)) {
                    return Err(refused(path, grant.folder.clone()));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::places;
    use std::path::{Path, PathBuf};

    #[test]
    fn places_of_a_copy() {
        let at = |names: &[&str]| -> Vec<PathBuf> {
            names
                .iter()
                .map(|name| Path::new("/d").join(name))
                .collect()
        };
        let three = at(&["crcr", "crcr-gui", "qt"]);
        assert_eq!(places(Path::new("/d/crcr")), three);
        assert_eq!(places(Path::new("/d/crcr (deleted)")), three);
        assert_eq!(places(Path::new("/d/crcr-0.2 (deleted)")), three);
        let renamed = at(&["crcr-0.2", "crcr", "crcr-gui", "qt"]);
        assert_eq!(places(Path::new("/d/crcr-0.2")), renamed);
        assert!(places(Path::new("/usr/bin/crcr")).is_empty());
    }
}
