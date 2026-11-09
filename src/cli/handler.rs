//! The optional handler for Windows files: `doctor --exe-handler` and `run --from-handler`.
use crate::cli::out::Out;
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::tools;
use crate::names::encode_path;
use crate::policy::forbidden::{
    follow, gone, io_failed, near_sandbox, read_small, typed, unresolved,
};
use crate::store::grants::{self, Grant};
use crate::store::handler::{self as record, ENTRY, Handler, other_entry};
use crate::texts;
use serde_json::json;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

mod entry;
mod lists;
#[cfg(test)]
mod tests;

use entry::desktop;
pub use entry::{State, state};

/// Set for the earlier handler: if it comes back to us, the window opens instead of a loop.
const LOOP: &str = "CRCR_FROM_HANDLER";

/// Below `application/`; `.exe` and every ending not named further down.
const EXE: [&str; 5] = [
    "application/x-msdownload",
    "application/x-ms-dos-executable",
    "application/vnd.microsoft.portable-executable",
    "application/x-dosexec",
    "application/x-ms-ne-executable",
];
const OTHER: [(&str, &[&str]); 4] = [
    ("msi", &["application/x-msi"]),
    ("bat", &["application/x-bat", "application/bat"]),
    (
        "lnk",
        &["application/x-ms-shortcut", "application/x-win-lnk"],
    ),
    ("url", &["application/x-mswinurl"]),
];

fn types() -> Vec<&'static str> {
    let other = OTHER.iter().flat_map(|(_, types)| types.iter().copied());
    EXE.into_iter().chain(other).collect()
}

/// The folders of the user and of the system; only `places` reads the environment.
pub struct Places {
    config: PathBuf,
    data: PathBuf,
    config_dirs: Vec<PathBuf>,
    data_dirs: Vec<PathBuf>,
    desktops: Vec<String>,
    bin_dirs: Vec<PathBuf>,
}

pub fn places() -> Option<Places> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let user = |name, below: &str| {
        let set = var(name).filter(|path: &PathBuf| path.is_absolute());
        let home = || std::env::home_dir().filter(|home| home.is_absolute());
        set.or_else(|| Some(home()?.join(below)))
    };
    let system = |name, fallback: &str| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty());
        let value = value.unwrap_or_else(|| fallback.into());
        std::env::split_paths(&value)
            .filter(|path| path.is_absolute())
            .collect()
    };
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    Some(Places {
        config: user("XDG_CONFIG_HOME", ".config")?,
        data: user("XDG_DATA_HOME", ".local/share")?,
        config_dirs: system("XDG_CONFIG_DIRS", "/etc/xdg"),
        data_dirs: system("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
        bin_dirs: system("PATH", "/usr/local/bin:/usr/bin"),
        desktops: desktops
            .split(':')
            .filter(|name| !name.is_empty() && !name.contains('/'))
            .map(str::to_ascii_lowercase)
            .collect(),
    })
}

impl Places {
    fn crcr(&self) -> PathBuf {
        self.config.join("crcr")
    }

    fn entry(&self) -> PathBuf {
        self.data.join("applications").join(ENTRY)
    }

    /// The `.desktop` file of another program, the user's folder first.
    fn found(&self, name: &str) -> Option<PathBuf> {
        let folders = std::iter::once(&self.data).chain(&self.data_dirs);
        let mut files = folders.map(|folder| folder.join("applications").join(name));
        files.find(|file| file.is_file())
    }

    /// The same, if its program is there too: `gio` would start nothing and tell nobody.
    fn startable(&self, name: &str) -> Option<PathBuf> {
        self.found(name)
            .filter(|file| entry::starts(file, &self.bin_dirs))
    }

    /// Every list name for `kind`, the winner first.
    fn named(&self, kind: &str) -> Vec<String> {
        let data = std::iter::once(&self.data).chain(&self.data_dirs);
        let folders: Vec<PathBuf> = std::iter::once(&self.config)
            .chain(&self.config_dirs)
            .cloned()
            .chain(data.map(|folder| folder.join("applications")))
            .collect();
        lists::named(&folders, &self.desktops, kind)
    }

    /// The lists of the user that `on` and `off` touch; `true` for the one that gets new lines.
    fn own_lists(&self) -> Result<Vec<(PathBuf, bool)>> {
        let mut all = vec![(self.config.join("mimeapps.list"), true)];
        let entries = match fs::read_dir(&self.config) {
            Ok(entries) => entries,
            Err(error) if gone(&error) => return Ok(all),
            Err(error) => return Err(io_failed(&self.config, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| io_failed(&self.config, error))?;
            let name = entry.file_name();
            if name.as_encoded_bytes().ends_with(b"-mimeapps.list") {
                all.push((entry.path(), false));
            }
        }
        Ok(all)
    }

    fn changes(&self, on: bool) -> Result<Vec<lists::Change>> {
        let types = types();
        let mut changes: Vec<lists::Change> = vec![];
        // `mimeapps.list` comes first, so a file with two names gets the new lines.
        for (path, add) in self.own_lists()? {
            let change = lists::prepare(&path, |old| lists::edit(old, &types, on, add))?;
            changes.extend(change.filter(|new| changes.iter().all(|c| c.path != new.path)));
        }
        Ok(changes)
    }
}

/// Folders and files that are not there yet, up to the first that is.
fn absent(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .take_while(|path| fs::symlink_metadata(path).is_err())
}

/// What `on` found out, for the output.
struct Done {
    previous: Vec<String>,
    /// Kinds without an earlier handler.
    missing: Vec<&'static str>,
    replaced: Option<PathBuf>,
}

/// `program` is this copy of crcr.
fn on(places: &Places, program: &Path) -> Result<Done> {
    let gui = program.with_file_name("crcr-gui");
    if !gui.is_file() {
        let args = vec![("path", encode_path(&gui))];
        return Err(Error::new(Kind::Refused, "not_found", args));
    }
    let text = desktop(program)?;
    // Everything is read and composed before the first write.
    let changes = places.changes(true)?;
    let old = record::load(&places.crcr())?.unwrap_or_default();
    let mut new = Handler {
        schema: 1,
        ..Handler::default()
    };
    for kind in types() {
        let named = places.named(kind);
        let found = named
            .iter()
            .find(|name| other_entry(name) && places.startable(name).is_some());
        // Already on and nothing behind us: the earlier record stays.
        let kept = || {
            old.previous
                .get(kind)
                .filter(|_| named.iter().any(|name| name == ENTRY))
        };
        if let Some(name) = found.or_else(kept) {
            new.previous.insert(kind.to_string(), name.clone());
        }
    }
    let entry = places.entry();
    let list = places.config.join("mimeapps.list");
    let mut created = old.created.clone();
    created.extend(absent(&list).chain(absent(&entry).skip(1)).map(encode_path));
    created.sort();
    created.dedup();
    new.created = created;
    let replaced = read_small(&entry)
        .ok()
        .and_then(|bytes| entry::program(&bytes))
        .filter(|other| other != program);
    let mut previous: Vec<String> = new.previous.values().cloned().collect();
    previous.sort();
    previous.dedup();
    let done = Done {
        previous,
        missing: std::iter::once(("exe", &EXE[..]))
            .chain(OTHER)
            .filter(|(_, types)| !types.iter().any(|kind| new.previous.contains_key(*kind)))
            .map(|(name, _)| name)
            .collect(),
        replaced,
    };
    record::save(&places.crcr(), new)?;
    if let Some(change) = lists::prepare(&entry, |_| text.clone().into_bytes())? {
        change.write()?;
    }
    for change in changes {
        change.write()?;
    }
    Ok(done)
}

fn off(places: &Places) -> Result<()> {
    let changes = places.changes(false)?;
    for change in changes {
        change.write()?;
    }
    let entry = places.entry();
    match fs::remove_file(&entry) {
        Err(error) if !gone(&error) => return Err(io_failed(&entry, error)),
        _ => {}
    }
    // Read last: a broken record must not keep our entry in place. Never on: nothing is written.
    let Some(old) = record::load(&places.crcr())? else {
        return Ok(());
    };
    record::save(
        &places.crcr(),
        Handler {
            schema: 1,
            ..Handler::default()
        },
    )?;
    let mut made: Vec<PathBuf> = old
        .created
        .iter()
        .filter_map(|text| crate::names::decode(text))
        .map(std::os::unix::ffi::OsStringExt::from_vec)
        .map(|text: OsString| text.into())
        .collect();
    // The deepest first. What is not empty stays.
    made.sort_by_key(|path| std::cmp::Reverse(path.as_os_str().len()));
    for path in made {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() == 0 => {
                let _ = fs::remove_file(&path);
            }
            Ok(meta) if meta.is_dir() => {
                let _ = fs::remove_dir(&path);
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn switch(turn_on: bool, out: &mut Out) -> Result<u8> {
    let places = places().ok_or_else(|| {
        io_failed(
            Path::new("~/.config/mimeapps.list"),
            "there is no home folder",
        )
    })?;
    if !turn_on {
        off(&places)?;
        out.line("handler_off", &vec![]);
    } else {
        let program = std::env::current_exe()
            .map_err(|error| io_failed(Path::new("/proc/self/exe"), error))?;
        // Without it the started entry can reach no earlier handler.
        if tools::find("gio").is_none() {
            let args = vec![("path", "/usr/bin/gio".to_string())];
            return Err(Error::new(Kind::Refused, "not_found", args));
        }
        let done = on(&places, &program)?;
        let previous = if done.previous.is_empty() {
            texts::text(texts::lang(), "label_none", &vec![])
        } else {
            done.previous.join(", ")
        };
        out.line("handler_on", &vec![("previous", previous)]);
        let mut warn = |code, args| out.warning(&Warning { code, args });
        for kind in done.missing {
            warn("handler_no_previous", vec![("kind", format!(".{kind}"))]);
        }
        if let Some(path) = done.replaced {
            warn("handler_replaced", vec![("path", encode_path(&path))]);
        }
        if let State::NotFirst(kind) = state(&places) {
            warn("handler_not_first", vec![("type", kind.to_string())]);
        }
    }
    out.result("doctor", json!({}));
    Ok(0)
}

/// Is the file in a sandbox, or could one have written it? What cannot be told counts as yes.
fn touches(file: &Path, grants: Result<Vec<Grant>>) -> bool {
    let (Ok(grants), Ok((Some(end), passed))) = (grants, follow(file)) else {
        return true;
    };
    let targets = grants::writable(&grants);
    // Another name of the same file may lie where a sandbox writes.
    let linked = targets
        .iter()
        .any(|target| target.try_exists().unwrap_or(true))
        && match fs::symlink_metadata(&end) {
            Ok(meta) => meta.is_file() && meta.nlink() > 1,
            Err(error) => !gone(&error),
        };
    let mut places = passed.iter().map(|(place, _)| place).chain([&end]);
    linked
        || places
            .any(|place| near_sandbox(place, targets.iter().map(PathBuf::as_path)) != Ok(false))
}

/// The `.desktop` file of the earlier handler for this kind of file.
fn earlier(places: &Places, file: &Path) -> Option<PathBuf> {
    let ending = file
        .extension()
        .map(|e| e.as_encoded_bytes().to_ascii_lowercase());
    let other = OTHER
        .iter()
        .find(|(name, _)| ending.as_deref() == Some(name.as_bytes()));
    let types = other.map_or(&EXE[..], |(_, types)| types);
    let record = record::load(&places.crcr()).ok()??;
    let name = types.iter().find_map(|kind| record.previous.get(*kind))?;
    places.startable(name)
}

/// `run --from-handler`: the earlier handler only if `touches` says no. Never returns on success.
pub fn open(file: &Path, _out: &mut Out) -> Result<u8> {
    let file = typed(file);
    if std::env::var_os(LOOP).is_none()
        && !touches(&file, grants::load())
        && let Some(entry) = places().and_then(|places| earlier(&places, &file))
        && let Some(gio) = tools::find("gio")
    {
        // Returns only if `gio` cannot start: then the window says what is wrong.
        let _ = Command::new(gio)
            .arg("launch")
            .args([&entry, &file])
            .env(LOOP, "1")
            .exec();
    }
    let program =
        std::env::current_exe().map_err(|error| io_failed(Path::new("/proc/self/exe"), error))?;
    let gui = program.with_file_name("crcr-gui");
    let error = Command::new(&gui).arg(&file).exec();
    Err(unresolved(&gui, error))
}
