use crate::error::{Error, Result};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::PathBuf;
/// `lock` or `running`; released when dropped.
#[derive(Debug)]
pub struct Lock {
    pub file: OwnedFd,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Shared,
    Exclusive,
}
/// Creates and returns the runtime folder of a root.
pub fn runtime(_root: BorrowedFd<'_>) -> Result<PathBuf> {
    Err(Error::not_built())
}
/// Waits at most 20 s, then `busy`.
pub fn lock(_runtime: BorrowedFd<'_>) -> Result<Lock> {
    Err(Error::not_built())
}
/// Never waits; None if somebody else holds it.
pub fn running(_runtime: BorrowedFd<'_>, _hold: Hold) -> Result<Option<Lock>> {
    Err(Error::not_built())
}
