use super::*;
use crate::error::Kind;
use crate::policy::forbidden::tests::{Tmp, arg, chmod, code};
use crate::store::grants::Mode as Way;
use crate::store::tags::{self, Definition};
use rustix::fs::FileType;
use std::fs;

mod access;
mod root;
mod rules;

/// Entries of a sandbox: path in `%XX` form and tags. Reads the identities from the disk.
fn list(root: &Path, entries: &[(&str, &[&str])], custom: &[(&str, &[Limit])]) {
    let crcr = root.join(".crcr");
    fs::create_dir_all(&crcr).unwrap();
    chmod(&crcr, 0o700);
    let entries = entries.iter().enumerate().map(|(number, (path, names))| {
        let bytes = decode(path).unwrap();
        let now = seen(&root.join(OsString::from_vec(bytes)));
        Entry {
            id: format!("{:032x}", number + 1),
            path: path.to_string(),
            ino: now.ino,
            btime: now.btime,
            fsid: now.fsid,
            tags: names.iter().map(|name| name.to_string()).collect(),
            engine_windows: None,
        }
    });
    let tags = Tags {
        schema: 1,
        tags: custom
            .iter()
            .map(|(name, limits)| {
                (
                    name.to_string(),
                    Definition {
                        limits: limits.to_vec(),
                    },
                )
            })
            .collect(),
        entries: entries.collect(),
    };
    save(root, &tags);
}

fn save(root: &Path, tags: &Tags) {
    tags::save(fs::File::open(root).unwrap().as_fd(), tags).unwrap();
}

fn seen(folder: &Path) -> Identity {
    Identity::read(fs::File::open(folder).unwrap().as_fd()).unwrap()
}

/// A grant that matches `folder` as it is now.
fn grant(folder: &Path, id: usize) -> Grant {
    let now = seen(folder);
    Grant {
        folder: encode_path(folder),
        id: format!("{id:032x}"),
        ino: now.ino,
        btime: now.btime,
        fsid: now.fsid,
        flag: "allow-path".into(),
        path: "/data/music".into(),
        mode: Way::Ro,
    }
}

fn find(tmp: &Tmp, path: &Path) -> Result<Root> {
    find_root_in(path, &tmp.host(), |_| {})
}

/// `<tmp>/home/Games` with these folders, all of them listed.
fn games(tmp: &Tmp, entries: &[(&str, &[&str])]) -> PathBuf {
    let root = tmp.folder("home/Games");
    for (path, _) in entries {
        fs::create_dir_all(root.join(path)).unwrap();
    }
    list(&root, entries, &[]);
    root
}

fn limits(unit: &Unit) -> Vec<(Limit, &str, Option<&str>)> {
    unit.limits
        .iter()
        .map(|a| (a.limit, a.from.to_str().unwrap(), a.via.as_deref()))
        .collect()
}
