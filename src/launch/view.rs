//! Which folders of a sandbox a unit sees (ADR 3.7).

use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use crate::policy::unit;
use crate::store::tags::{Entry, Limit, Tags};
use std::path::{Path, PathBuf};

/// Each pin takes mounts of the system, which allows a limited number.
const MOST: usize = 500;

/// One folder of the walk of ADR 3.7, relative to the root, outermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Pin(PathBuf),
    Mask(PathBuf),
    /// An empty `mask` that shows only the unit's own folder in it.
    Own {
        mask: PathBuf,
        unit: PathBuf,
    },
}

/// `flagged`: units with an access flag. `once`: masks only.
pub fn walk(tags: &Tags, flagged: &[PathBuf], unit: &Path, once: bool) -> Result<Vec<Step>> {
    let folders = unit::folders(tags);
    if folders.len() > MOST {
        let args = vec![("n", folders.len().to_string()), ("max", MOST.to_string())];
        return Err(Error::new(Kind::Refused, "too_many_folders", args));
    }
    // `.` as an empty path, so that every folder starts with the root.
    let plain = |path: &Path| path.strip_prefix(".").unwrap_or(path).to_path_buf();
    let unit = plain(unit);
    let flagged: Vec<PathBuf> = flagged.iter().map(|path| plain(path)).collect();
    let entry = |folder: &Path| {
        let name = encode_path(folder);
        tags.entries.iter().find(move |entry| entry.path == name)
    };
    let alone = |folder: &Path| {
        let mut way = folder.ancestors();
        way.any(|part| {
            let part = if part.as_os_str().is_empty() {
                Path::new(".")
            } else {
                part
            };
            entry(part).is_some_and(|entry| no_share(tags, entry))
        })
    };
    let hidden = |folder: &PathBuf| {
        *folder != unit && entry(folder).is_some() && (flagged.contains(folder) || alone(folder))
    };

    let mut steps = Vec::new();
    // The mask that holds the unit, and the last one that does not.
    let mut own: Option<PathBuf> = None;
    let mut masked: Option<PathBuf> = None;
    let below_root = !unit.as_os_str().is_empty();
    if below_root && (alone(&unit) || flagged.contains(&PathBuf::new())) {
        own = Some(PathBuf::new());
        steps.push(Step::Own {
            mask: ".".into(),
            unit: unit.clone(),
        });
    }
    for folder in folders {
        let within = |mask: &Option<PathBuf>| mask.as_ref().is_some_and(|m| folder.starts_with(m));
        let below_unit = folder != unit && folder.starts_with(&unit);
        if within(&masked) || within(&own) && !below_unit {
            continue;
        }
        if !hidden(&folder) {
            if !once {
                steps.push(Step::Pin(folder));
            }
        } else if unit.starts_with(&folder) {
            own = Some(folder.clone());
            steps.push(Step::Own {
                mask: folder,
                unit: unit.clone(),
            });
        } else {
            masked = Some(folder.clone());
            steps.push(Step::Mask(folder));
        }
    }
    Ok(steps)
}

fn no_share(tags: &Tags, entry: &Entry) -> bool {
    entry.tags.iter().any(|name| {
        let custom = tags.tags.get(name);
        name == "no-share" || custom.is_some_and(|tag| tag.limits.contains(&Limit::NoShare))
    })
}

#[cfg(test)]
mod tests;
