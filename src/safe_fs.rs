use crate::error::{Error, Result};
use std::ffi::OsStr;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::Path;
/// Opens a regular file below `dir`; no link anywhere on the way.
pub fn open_below(_dir: BorrowedFd<'_>, _path: &Path) -> Result<OwnedFd> {
    Err(Error::not_built())
}
/// Copies at most `size` bytes into a new file `name` in `dir`; never overwrites, removes its own `.part` on failure.
pub fn copy_new(
    _from: BorrowedFd<'_>,
    _size: u64,
    _dir: BorrowedFd<'_>,
    _name: &OsStr,
) -> Result<()> {
    Err(Error::not_built())
}
/// Deletes `name` in `dir` with its contents; links are removed, never entered.
pub fn remove_tree(_dir: BorrowedFd<'_>, _name: &OsStr) -> Result<()> {
    Err(Error::not_built())
}
