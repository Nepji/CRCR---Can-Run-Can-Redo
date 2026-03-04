use crate::cli::out::Out;
use crate::error::{Error, Result};
use crate::launch::plan::Request;
/// `show`: `--plan`.
pub fn run(_request: Request, _show: bool, _out: &mut Out) -> Result<u8> {
    Err(Error::not_built())
}
