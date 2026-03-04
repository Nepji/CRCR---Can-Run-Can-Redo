pub mod checks;
pub mod escape;
pub mod fixes;
use crate::cli::out::Out;
use crate::error::{Error, Result};
use std::path::Path;
pub fn run(_folder: Option<&Path>, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
