use crate::error::{Result, Warning};
#[derive(Debug, Default)]
pub struct Gpu {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub warnings: Vec<Warning>,
}
/// Looks at files only; never opens a device. Empty: software rendering.
pub fn find() -> Result<Gpu> {
    Ok(Gpu::default())
}
