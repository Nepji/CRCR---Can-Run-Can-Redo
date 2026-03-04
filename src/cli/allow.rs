use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn run(_folder: &Path, _path: &Path, _rw: bool, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
