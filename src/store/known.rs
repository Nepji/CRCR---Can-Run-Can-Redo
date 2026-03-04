use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
pub fn load() -> Result<Vec<PathBuf>> {
    Err(Error::not_built())
}
/// Adds a resolved root and drops roots that are gone, ADR 3.2.
pub fn add(_root: &Path) -> Result<()> {
    Err(Error::not_built())
}
