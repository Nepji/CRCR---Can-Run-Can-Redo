use crate::error::{Error, Result};
use crate::launch::protocol::Checks;
pub fn measure(_pins: &[String], _masks: &[String]) -> Result<Checks> {
    Err(Error::not_built())
}
