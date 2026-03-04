use crate::error::Warning;
/// Command or name of what is missing, by `ID` of `/etc/os-release`.
pub fn fix(_check: &str, _distribution: &str) -> Option<Warning> {
    None
}
