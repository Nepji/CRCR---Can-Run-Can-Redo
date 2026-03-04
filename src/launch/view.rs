use crate::error::{Error, Result};
use crate::store::tags::Tags;
use std::path::{Path, PathBuf};
/// One folder of the walk of ADR 3.7, relative to the root, outermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Pin(PathBuf),
    Mask(PathBuf),
    Own { mask: PathBuf, unit: PathBuf },
}
/// `flagged`: units with an access flag. `once`: masks only.
pub fn walk(_tags: &Tags, _flagged: &[PathBuf], _unit: &Path, _once: bool) -> Result<Vec<Step>> {
    Err(Error::not_built())
}
