use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Read,
    Write,
    TakeOut,
    SandboxRoot,
}
/// Resolves `target` and checks it against ADR 2.5; returns the resolved path.
pub fn check(_target: &Path, _purpose: Purpose, _root: Option<&Path>) -> Result<PathBuf> {
    Err(Error::not_built())
}
