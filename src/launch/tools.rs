use crate::error::{Error, Result};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;
/// ADR 2.1, "Host tools"; None if missing or not trusted.
pub fn find(name: &str) -> Option<PathBuf> {
    find_in(&["/usr/bin", "/usr/sbin", "/bin", "/sbin"], name, 0)
}
/// Follows links: what counts is the file that would run.
fn find_in(folders: &[impl AsRef<Path>], name: &str, owner: u32) -> Option<PathBuf> {
    let mut paths = folders.iter().map(|folder| folder.as_ref().join(name));
    paths.find(|path| {
        std::fs::metadata(path).is_ok_and(|file| {
            file.is_file()
                && file.uid() == owner
                && file.mode() & 0o022 == 0
                && file.mode() & 0o111 != 0
        })
    })
}
/// Runs a tool and kills it after `limit`.
pub fn ask(_tool: &Path, _args: &[&str], _limit: Duration) -> Result<Output> {
    Err(Error::not_built())
}

#[cfg(test)]
mod tests;
