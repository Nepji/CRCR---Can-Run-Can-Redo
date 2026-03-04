use crate::error::{Error, Result};
use std::os::fd::BorrowedFd;
/// Writes `name` in `dir` as in ADR 3.1, "Writing".
pub fn write(_dir: BorrowedFd<'_>, _name: &str, _bytes: &[u8]) -> Result<()> {
    Err(Error::not_built())
}
