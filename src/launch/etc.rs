use super::args::Bwrap;
use crate::error::{Error, Result};
/// Adds the `/etc` allowlist and the generated files.
pub fn add(_bwrap: &mut Bwrap, _machine_id: &str, _resolv_conf: &str) -> Result<()> {
    Err(Error::not_built())
}
