use crate::error::{Error, Result};
/// The attempts that got out; empty is good.
pub fn test() -> Result<Vec<String>> {
    Err(Error::not_built())
}
