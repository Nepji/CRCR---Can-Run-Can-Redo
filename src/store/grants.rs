use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Ro,
    Rw,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub folder: String,
    pub id: String,
    pub ino: String,
    pub btime: String,
    pub fsid: String,
    pub flag: String,
    pub path: String,
    pub mode: Mode,
}
pub fn load() -> Result<Vec<Grant>> {
    Err(Error::not_built())
}
/// Reads, changes and writes under the lock of ADR 3.2.
pub fn change(_change: impl FnOnce(&mut Vec<Grant>)) -> Result<()> {
    Err(Error::not_built())
}
