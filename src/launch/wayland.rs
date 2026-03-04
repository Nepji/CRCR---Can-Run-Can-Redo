use crate::error::{Result, Warning};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
#[derive(Debug)]
pub struct Display {
    /// Socket to mount.
    pub socket: PathBuf,
    /// Keeps the security context alive.
    pub context: Option<OwnedFd>,
    /// Further arguments of the private Xwayland.
    pub xwayland: Vec<String>,
    pub warnings: Vec<Warning>,
}
/// None: start without a display.
pub fn connect(_runtime: &Path) -> Result<Option<Display>> {
    Ok(None)
}
