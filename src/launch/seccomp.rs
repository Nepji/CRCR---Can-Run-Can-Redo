use crate::error::{Error, Result};
use std::os::fd::OwnedFd;
#[derive(Debug)]
pub struct Filters {
    pub general: OwnedFd,
    pub families: OwnedFd,
}
/// Both filters of ADR 3.9 as memfds.
pub fn filters() -> Result<Filters> {
    Err(Error::not_built())
}
