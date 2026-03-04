use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn set(_folder: &Path, _engine: &str, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
pub fn list(_out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
