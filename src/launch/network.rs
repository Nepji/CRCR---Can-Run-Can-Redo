use crate::error::{Result, Warning};
#[derive(Debug, Default)]
pub struct Network {
    /// Arguments of `pasta` up to `--`.
    pub pasta: Vec<String>,
    pub rules: String,
    pub resolv_conf: String,
    pub warnings: Vec<Warning>,
}
/// None: start without network.
pub fn prepare() -> Result<Option<Network>> {
    Ok(None)
}
