use crate::error::{Error, Result, Warning};
use crate::store::grants::Grant;
use crate::store::tags::{Limit, Tags};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
#[derive(Debug)]
pub struct Root {
    pub path: PathBuf,
    pub dir: OwnedFd,
    pub tags: Tags,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub limit: Limit,
    pub from: PathBuf,
    pub via: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Unit {
    /// Relative to the root.
    pub folder: PathBuf,
    pub id: String,
    pub limits: Vec<Active>,
    pub access: Option<Grant>,
    pub engine_windows: Option<String>,
    pub warnings: Vec<Warning>,
}
/// Rules 1-3 of ADR 2.3; loads the file but does not match its entries.
pub fn find_root(_path: &Path) -> Result<Root> {
    Err(Error::not_built())
}
/// Rule 4.
pub fn check(_root: &Root) -> Result<()> {
    Err(Error::not_built())
}
/// Rule 5. `path` is resolved and lies in the root.
pub fn unit(_root: &Root, _path: &Path) -> Result<Unit> {
    Err(Error::not_built())
}
