//! Every test works and deletes only below its own `target/safe-fs-tests/<name>-<pid>/`.

use super::*;
use crate::error::Kind;
use std::fs::{self, File, Permissions};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;

mod copy;
mod open;
mod remove;

fn base() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target/safe-fs-tests")
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(test: &str) -> Tmp {
        let tmp = Tmp(base().join(format!("{test}-{}", std::process::id())));
        tmp.delete();
        fs::create_dir_all(tmp.at("box")).unwrap();
        fs::create_dir(tmp.at("outside")).unwrap();
        fs::write(tmp.at("outside/keep"), "keep\n").unwrap();
        mode(&tmp.at("outside/keep"), 0o640);
        tmp
    }

    fn at(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }

    fn boxed(&self) -> File {
        File::open(self.at("box")).unwrap()
    }

    fn delete(&self) {
        assert!(self.0.starts_with(base()) && self.0 != base());
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn intact(&self) {
        let keep = self.at("outside/keep");
        assert_eq!(fs::read_to_string(&keep).unwrap(), "keep\n");
        assert_eq!(mode_of(&keep), 0o640);
    }

    /// The last line of every test.
    fn done(self) {
        self.intact();
        self.delete();
    }
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn os(bytes: &[u8]) -> &OsStr {
    OsStr::from_bytes(bytes)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Names in a folder, sorted.
fn names(folder: &Path) -> Vec<std::ffi::OsString> {
    let entries = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
    names.sort();
    names
}

fn exchange(a: &Path, b: &Path) -> bool {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE).is_ok()
}
