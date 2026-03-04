use super::plan::Plan;
use crate::error::{Error, Result};
use std::os::fd::OwnedFd;
/// `bwrap` options with `@N` for `files[N]`, and what the supervisor must find.
#[derive(Debug, Default)]
pub struct Bwrap {
    pub args: Vec<String>,
    pub files: Vec<OwnedFd>,
    pub pins: Vec<String>,
    pub masks: Vec<String>,
}
pub fn build(_plan: &Plan) -> Result<Bwrap> {
    Err(Error::not_built())
}
