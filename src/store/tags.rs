use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::fd::BorrowedFd;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Limit {
    NoNet,
    NoShare,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub limits: Vec<Limit>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Entry {
    pub id: String,
    /// Relative to the root, `%XX` form, "." for the root.
    pub path: String,
    pub ino: String,
    pub btime: String,
    pub fsid: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_windows: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tags {
    pub schema: u32,
    #[serde(default)]
    pub tags: BTreeMap<String, Definition>,
    #[serde(rename = "entry")]
    pub entries: Vec<Entry>,
}
/// Reads and checks `<root>/.crcr/tags.toml`; `tags_missing` or `tags_invalid`.
pub fn load(_root: BorrowedFd<'_>) -> Result<Tags> {
    Err(Error::not_built())
}
/// The caller holds the root's `lock`.
pub fn save(_root: BorrowedFd<'_>, _tags: &Tags) -> Result<()> {
    Err(Error::not_built())
}
