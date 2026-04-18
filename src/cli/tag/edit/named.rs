//! Which sandbox and listed folder a typed name means.

use super::{full, refused};
use crate::error::Result;
use crate::names::encode_path;
use crate::policy::forbidden::{typed, unresolved};
use crate::policy::unit::{self, Root};
use rustix::io::Errno;
use std::path::{Component, Path, PathBuf};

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
