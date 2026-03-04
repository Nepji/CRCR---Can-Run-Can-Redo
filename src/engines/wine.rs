use super::{Installed, Parts};
use crate::error::{Error, Result};
use std::ffi::OsString;
use std::path::Path;
/// `file` is the inside path; `first` is false for a program that joins.
pub fn parts(_engine: &Installed, _file: &Path, _args: &[OsString], _first: bool) -> Result<Parts> {
    Err(Error::not_built())
}
