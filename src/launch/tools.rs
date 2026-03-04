use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;
/// ADR 2.1, "Host tools"; None if missing or not trusted.
pub fn find(_name: &str) -> Option<PathBuf> {
    None
}
/// Runs a tool and kills it after `limit`.
pub fn ask(_tool: &Path, _args: &[&str], _limit: Duration) -> Result<Output> {
    Err(Error::not_built())
}
