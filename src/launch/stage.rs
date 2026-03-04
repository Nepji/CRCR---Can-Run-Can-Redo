use crate::error::{Error, Result};
use std::path::Path;
/// `crcr __stage DIR`.
pub fn main(_dir: &Path) -> Result<u8> {
    Err(Error::not_built())
}
