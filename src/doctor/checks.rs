use crate::error::{Error, Result, Warning};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Warning,
    Blocked,
}
/// `name` is a `check_...` key without its prefix; `lost` and `fix` are texts.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub state: State,
    pub lost: Vec<Warning>,
    pub fix: Vec<Warning>,
    /// The technical cause, not translated.
    pub detail: Option<String>,
}
pub fn all() -> Result<Vec<Check>> {
    Err(Error::not_built())
}
