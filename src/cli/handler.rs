use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn switch(_on: bool, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
/// `run --from-handler`.
pub fn open(_file: &Path, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
