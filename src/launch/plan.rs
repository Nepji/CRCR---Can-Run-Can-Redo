use crate::engines::Installed;
use crate::error::{Error, Result, Warning};
use crate::policy::unit::{Root, Unit};
use std::ffi::OsString;
use std::path::PathBuf;
#[derive(Debug, Clone)]
pub struct Request {
    pub file: PathBuf,
    pub args: Vec<OsString>,
    pub engine: Option<String>,
    pub once: bool,
    /// `crcr open`: no network, no sound, throwaway home.
    pub viewer: bool,
}
#[derive(Debug)]
pub struct Plan {
    pub request: Request,
    pub root: Root,
    pub unit: Unit,
    pub engine: Installed,
    pub warnings: Vec<Warning>,
}
/// Decides everything and starts nothing.
pub fn make(_request: Request) -> Result<Plan> {
    Err(Error::not_built())
}
