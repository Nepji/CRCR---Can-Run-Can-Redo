pub mod native;
pub mod proton;
pub mod wine;
use crate::error::{Error, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    Wine,
    Proton(String),
    Native,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub engine: Engine,
    pub folder: PathBuf,
}
/// What an engine adds to a launch.
#[derive(Debug, Default)]
pub struct Parts {
    pub argv: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub stop: Vec<String>,
    /// Host folder or file, inside path, writable.
    pub mounts: Vec<(PathBuf, String, bool)>,
    pub needs_display: bool,
    pub needs_xwayland: bool,
}
pub fn installed() -> Result<Vec<Installed>> {
    Err(Error::not_built())
}
/// Rule 6 of ADR 2.3.
pub fn choose(_file: &Path, _asked: Option<&str>, _folder: Option<&str>) -> Result<Installed> {
    Err(Error::not_built())
}
