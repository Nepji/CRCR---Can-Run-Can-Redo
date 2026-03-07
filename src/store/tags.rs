use super::atomic::{self, Bad, Check};
use crate::error::{Error, Kind, Result};
use crate::names::{decode, encode_path};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Limit {
    NoNet,
    NoShare,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub limits: Vec<Limit>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Entry {
    pub id: String,
    /// Relative to the root, `%XX` form, "." for the root.
    pub path: String,
    pub ino: String,
    pub btime: String,
    pub fsid: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_windows: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tags {
    pub schema: u32,
    #[serde(default)]
    pub tags: BTreeMap<String, Definition>,
    #[serde(rename = "entry")]
    pub entries: Vec<Entry>,
}
/// Reads and checks `<root>/.crcr/tags.toml`; `tags_missing` or `tags_invalid`.
pub fn load(root: BorrowedFd<'_>) -> Result<Tags> {
    let bytes = atomic::read(folder(root)?, "tags.toml").map_err(|bad| refused(root, bad))?;
    atomic::parse(&bytes)
        .and_then(|tags| check(&tags).map(|()| tags))
        .map_err(|problem| refused(root, Bad::Problem(problem)))
}

/// The caller holds the root's `lock`.
pub fn save(root: BorrowedFd<'_>, tags: &Tags) -> Result<()> {
    let text = check(tags)
        .and_then(|()| atomic::compose(tags))
        .map_err(|problem| refused(root, Bad::Problem(problem)))?;
    atomic::write(folder(root)?.as_fd(), "tags.toml", text.as_bytes())
}

fn folder(root: BorrowedFd<'_>) -> Result<OwnedFd> {
    atomic::open_dir(root, Path::new(".crcr"), ".crcr").map_err(|bad| refused(root, bad))
}

fn refused(root: BorrowedFd<'_>, bad: Bad) -> Error {
    let mut args = vec![("root", encode_path(&atomic::shown(root)))];
    let code = match bad {
        Bad::Missing => "tags_missing",
        Bad::Problem(problem) => {
            args.push(("problem", problem.chars().take(200).collect()));
            "tags_invalid"
        }
    };
    Error::new(Kind::Refused, code, args)
}

/// What `load` and `save` both demand. Disk and tag definitions are judged by the rules, not here.
fn check(tags: &Tags) -> Check {
    if tags.schema != 1 {
        return Err(format!("schema {} is not supported", tags.schema));
    }
    for name in tags.tags.keys() {
        if !is_name(name) {
            return Err(format!("'{name}' is not a tag name"));
        }
    }
    let (mut ids, mut paths) = (BTreeSet::new(), BTreeSet::new());
    for entry in &tags.entries {
        check_id(&entry.id)?;
        check_identity(&entry.ino, &entry.btime, &entry.fsid)?;
        let path = &entry.path;
        if path != "." && !decode(path).is_some_and(|bytes| plain(&bytes)) {
            return Err(format!("'{path}' is not a path in the sandbox"));
        }
        if !ids.insert(&entry.id) {
            return Err(format!("id {} is used twice", entry.id));
        }
        // One canonical form: equal texts are equal bytes.
        if !paths.insert(path.as_str()) {
            return Err(format!("path '{path}' is listed twice"));
        }
        if let Some(engine) = &entry.engine_windows {
            let proton = engine.strip_prefix("proton:");
            if !matches!(engine.as_str(), "wine" | "proton")
                && !proton.is_some_and(|name| !name.is_empty() && !name.contains('/'))
            {
                return Err(format!("'{engine}' is not an engine"));
            }
        }
    }
    if !paths.contains(".") {
        return Err("the root is not listed".into());
    }
    Ok(())
}

fn is_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && !name.starts_with('-')
        && !name.starts_with("no-")
        && !name.starts_with("allow-")
        && name
            .bytes()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// No empty, `.` or `..` part.
pub(super) fn plain(path: &[u8]) -> bool {
    path.split(|&byte| byte == b'/')
        .all(|part| !matches!(part, b"" | b"." | b".."))
}

fn hex(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn check_id(id: &str) -> Check {
    if hex(id, 32) {
        Ok(())
    } else {
        Err(format!("'{id}' is not an id"))
    }
}

/// The text forms of ADR 3.1.
pub(super) fn check_identity(ino: &str, btime: &str, fsid: &str) -> Check {
    if !ino.parse::<u64>().is_ok_and(|n| n.to_string() == ino) {
        return Err(format!("'{ino}' is not an inode number"));
    }
    let time = btime.split_once('.').is_some_and(|(seconds, nanos)| {
        seconds
            .parse::<i64>()
            .is_ok_and(|n| n.to_string() == seconds)
            && nanos.len() == 9
            && nanos.bytes().all(|c| c.is_ascii_digit())
    });
    if !time {
        return Err(format!("'{btime}' is not a creation time"));
    }
    if !fsid.is_empty() && !hex(fsid, 16) {
        return Err(format!("'{fsid}' is not a filesystem id"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
