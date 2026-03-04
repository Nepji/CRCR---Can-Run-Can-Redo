use crate::cli::args::Source;
use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
pub fn run(_files: &[PathBuf], _to: &Path, _from: &Source, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
