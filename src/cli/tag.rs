use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn add(_folder: &Path, _names: &[String], _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
pub fn define(
    _name: &str,
    _limits: &[String],
    _sandbox: Option<&Path>,
    _out: &mut Out,
) -> Result<u8> {
    Err(Error::not_built())
}
pub fn undefine(_name: &str, _sandbox: Option<&Path>, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
