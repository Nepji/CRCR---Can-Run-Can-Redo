//! The `mimeapps.list` files: editing on bytes, reading who is first, and writing back.
use crate::error::Result;
use crate::policy::forbidden::{io_failed, read_small};
use crate::store::atomic;
use crate::store::handler::ENTRY;
use rustix::fs::{Access, access};
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const DEFAULT: &[u8] = b"[Default Applications]";
const GROUPS: [&[u8]; 3] = [DEFAULT, b"[Added Associations]", b"[Removed Associations]"];

fn body(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn header(line: &[u8]) -> Option<&[u8]> {
    let line = line.trim_ascii();
    (line.starts_with(b"[") && line.ends_with(b"]")).then_some(line)
}

/// The key, trimmed, and where the value starts.
fn entry(line: &[u8]) -> Option<(&[u8], usize)> {
    let line = body(line);
    if line.trim_ascii_start().starts_with(b"#") {
        return None;
    }
    let equals = line.iter().position(|byte| *byte == b'=')?;
    let value = &line[equals + 1..];
    let start = line.len() - value.trim_ascii_start().len();
    Some((line[..equals].trim_ascii(), start))
}

/// Takes the line break off the last line.
fn cut(lines: &mut [Vec<u8>]) {
    if let Some(last) = lines.last_mut() {
        let length = body(last).len();
        last.truncate(length);
    }
}

/// Takes our name out of every group; a line and then a default group that became empty go too.
fn remove(old: &[u8]) -> Vec<u8> {
    let mut lines: Vec<Vec<u8>> = vec![];
    let mut group: &[u8] = b"";
    // Where the default group starts, and whether it lost a line.
    let (mut start, mut lost) = (None::<usize>, false);
    fn close(lines: &mut Vec<Vec<u8>>, start: Option<usize>, lost: bool) {
        let Some(start) = start.filter(|_| lost) else {
            return;
        };
        if lines[start + 1..].iter().all(|l| l.trim_ascii().is_empty()) {
            let header = lines.remove(start);
            if !header.ends_with(b"\n") {
                cut(&mut lines[..start]);
            }
        }
    }
    for line in old.split_inclusive(|byte| *byte == b'\n') {
        if let Some(name) = header(line) {
            close(&mut lines, start, lost);
            group = name;
            (start, lost) = ((group == DEFAULT).then_some(lines.len()), false);
        }
        let found = entry(line).filter(|_| GROUPS.contains(&group));
        let Some((_, at)) = found else {
            lines.push(line.to_vec());
            continue;
        };
        let text = body(line);
        let value = &text[at..];
        let parts = || value.split(|byte| *byte == b';');
        if !parts().any(|part| part.trim_ascii() == ENTRY.as_bytes()) {
            lines.push(line.to_vec());
            continue;
        }
        let kept: Vec<&[u8]> = parts()
            .filter(|part| part.trim_ascii() != ENTRY.as_bytes())
            .collect();
        // Nothing left at all: the value was empty before `on`, which then wrote no `;`.
        let empty_before = kept.is_empty();
        let kept = kept.join(&b';');
        if empty_before || !kept.is_empty() {
            lines.push([&text[..at], &kept, &line[text.len()..]].concat());
            continue;
        }
        lost = true;
        // The last line had no line break: the one before it gets none back.
        if !line.ends_with(b"\n") {
            cut(&mut lines);
        }
    }
    close(&mut lines, start, lost);
    lines.concat()
}

/// `on`: our name in front of every default line of these types; `add` makes the missing lines.
pub(super) fn edit(old: &[u8], types: &[&str], on: bool, add: bool) -> Vec<u8> {
    let clean = remove(old);
    if !on {
        return clean;
    }
    let end: &[u8] = if clean.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut lines: Vec<Vec<u8>> = vec![];
    let mut group: &[u8] = b"";
    let mut missing: Vec<&str> = types.to_vec();
    // Behind the last line of the first default group that is not blank.
    let (mut insert, mut first) = (None, true);
    for line in clean.split_inclusive(|byte| *byte == b'\n') {
        if let Some(name) = header(line) {
            first &= group != DEFAULT;
            group = name;
        }
        let mut line = line.to_vec();
        if group == DEFAULT {
            if let Some((key, at)) = entry(&line) {
                let ours = |kind: &&str| kind.as_bytes() == key;
                if types.iter().any(ours) {
                    missing.retain(|kind| !ours(kind));
                    let end = if at == body(&line).len() { "" } else { ";" };
                    line.splice(at..at, format!("{ENTRY}{end}").into_bytes());
                }
            }
            if first && !line.trim_ascii().is_empty() {
                insert = Some(lines.len() + 1);
            }
        }
        lines.push(line);
    }
    if !add || missing.is_empty() {
        return lines.concat();
    }
    let new = missing.iter().map(|kind| format!("{kind}={ENTRY};"));
    let mut new: Vec<Vec<u8>> = new.map(String::into_bytes).collect();
    if insert.is_none() {
        new.insert(0, DEFAULT.to_vec());
    }
    let at = insert.unwrap_or(lines.len());
    let open = at > 0 && !lines[at - 1].ends_with(b"\n");
    if open {
        lines[at - 1].extend_from_slice(end);
    }
    let count = new.len();
    for (number, line) in new.iter_mut().enumerate() {
        // A file without a final line break stays without one.
        if !(open && number + 1 == count) {
            line.extend_from_slice(end);
        }
    }
    lines.splice(at..at, new);
    lines.concat()
}

/// The names of the default lines of `kind`, in their order.
fn defaults(list: &[u8], kind: &str) -> Vec<String> {
    let mut group: &[u8] = b"";
    let mut names = vec![];
    for line in list.split_inclusive(|byte| *byte == b'\n') {
        group = header(line).unwrap_or(group);
        let found = entry(line).filter(|(key, _)| group == DEFAULT && *key == kind.as_bytes());
        let Some((_, at)) = found else { continue };
        let parts = body(line)[at..].split(|byte| *byte == b';');
        let parts = parts.filter_map(|part| std::str::from_utf8(part.trim_ascii()).ok());
        names.extend(parts.filter(|name| !name.is_empty()).map(str::to_string));
    }
    names
}

/// Every name for `kind`, the winning list first (freedesktop mime-apps order).
pub(super) fn named(folders: &[PathBuf], desktops: &[String], kind: &str) -> Vec<String> {
    let mut names = vec![];
    for folder in folders {
        let own = desktops.iter().map(|d| format!("{d}-mimeapps.list"));
        for list in own.chain(["mimeapps.list".to_string()]) {
            if let Ok(bytes) = read_small(&folder.join(list)) {
                names.extend(defaults(&bytes, kind));
            }
        }
    }
    names
}

/// A list to write: where it really is, what it held, and what it gets.
pub(super) struct Change {
    pub(super) path: PathBuf,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
    mode: u32,
}

/// Reads and composes, writes nothing; None if the bytes stay.
pub(super) fn prepare(path: &Path, edit: impl Fn(&[u8]) -> Vec<u8>) -> Result<Option<Change>> {
    let failed = |reason: &dyn std::fmt::Display| io_failed(path, reason.to_string());
    let (path, old, mode) = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => (path.to_path_buf(), None, 0o600),
        Err(error) => return Err(failed(&error)),
        Ok(_) => {
            // A link stays a link: what changes is its target. Two names of one file give one path.
            let real = fs::canonicalize(path).map_err(|error| failed(&error))?;
            // Refuses a folder, a FIFO and over 1 MiB.
            let old = read_small(&real).map_err(|error| failed(&error))?;
            let meta = fs::metadata(&real).map_err(|error| failed(&error))?;
            if meta.uid() != rustix::process::geteuid().as_raw() {
                return Err(failed(&"it belongs to another user"));
            }
            (real, Some(old), meta.mode() & 0o7777)
        }
    };
    let new = edit(old.as_deref().unwrap_or_default());
    if new == old.as_deref().unwrap_or_default() {
        return Ok(None);
    }
    if old.is_some() && mode & 0o200 == 0 {
        return Err(failed(&"it is read-only"));
    }
    // The nearest folder that is there must take a new name.
    if let Some(folder) = path.ancestors().skip(1).find(|folder| folder.exists()) {
        access(folder, Access::WRITE_OK | Access::EXEC_OK).map_err(|error| failed(&error))?;
    }
    Ok(Some(Change {
        path,
        old,
        new,
        mode,
    }))
}

impl Change {
    /// Temporary file, `fsync`, a second look at the old file, rename, folder `fsync`.
    pub(super) fn write(self) -> Result<()> {
        let failed = |error: std::io::Error| io_failed(&self.path, error);
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        let mut builder = DirBuilder::new();
        builder
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(failed)?;
        let id = atomic::random().map_err(failed)?;
        let temporary = folder.join(format!(".crcr.{id}"));
        let moved = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            let mut file = options.open(&temporary)?;
            file.write_all(&self.new)?;
            file.set_permissions(Permissions::from_mode(self.mode))?;
            file.sync_all()?;
            let now = match read_small(&self.path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            if now != self.old {
                return Err(std::io::Error::other(
                    "changed by another program meanwhile",
                ));
            }
            fs::rename(&temporary, &self.path)?;
            File::open(folder)?.sync_all()
        })();
        moved.map_err(|error| {
            // Best effort: the first error is the one to report.
            let _ = fs::remove_file(&temporary);
            failed(error)
        })
    }
}
