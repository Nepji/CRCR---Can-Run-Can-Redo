use crate::error::{Error, Result};
use std::os::fd::OwnedFd;
/// `crcr __inside FD`.
pub fn main(_control: OwnedFd) -> Result<u8> {
    Err(Error::not_built())
}
