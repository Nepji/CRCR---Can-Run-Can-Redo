use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn one(_old: &Path, _new: &Path, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
pub fn copied(_root: &Path, _yes: bool, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
