use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Child;
#[derive(Debug)]
pub struct Sound {
    pub socket: PathBuf,
    pub server: Child,
}
/// None: start silent.
pub fn start(_runtime: &Path) -> Result<Option<Sound>> {
    Ok(None)
}
pub fn stop(_sound: Sound) -> Result<()> {
    Err(Error::not_built())
}
