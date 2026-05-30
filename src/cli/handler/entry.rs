//! Our `.desktop` file, and what `doctor` can say about it.
use super::{Places, types};
use crate::error::{Error, Kind, Result};
use crate::names::{encode_path, is_unsafe};
use crate::policy::forbidden::read_small;
use crate::store::handler::ENTRY;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const TEMPLATE: &str = include_str!("../../../data/exe-handler/crcr-exe.desktop");
/// The start of the `Exec` line in the template, up to the program path, and what follows the path.
const EXEC: (&str, &str) = ("Exec=/usr/bin/env \"", "\" run --from-handler %f");

/// What `doctor` says about the double click.
#[derive(Debug, PartialEq)]
pub enum State {
    Off,
    On,
    /// Another program wins for this type: it starts without a sandbox.
    NotFirst(&'static str),
    /// Our `.desktop` file, or the program that it names, is not there.
    Gone(PathBuf),
    /// The window that our program starts is not there.
    NoGui(PathBuf),
}

pub fn state(places: &Places) -> State {
    let entry = places.entry();
    let Ok(text) = read_small(&entry) else {
        let ours = |kind| places.named(kind).iter().any(|name| name == ENTRY);
        return if types().into_iter().any(ours) {
            State::Gone(entry)
        } else {
            State::Off
        };
    };
    match program(&text) {
        None => return State::Gone(entry),
        Some(program) if !program.is_file() => return State::Gone(program),
        Some(program) => {
            let gui = program.with_file_name("crcr-gui");
            if !gui.is_file() {
                return State::NoGui(gui);
            }
        }
    }
    // Any name before ours counts: KDE takes even one whose program is gone.
    let lost = |kind: &&str| places.named(kind).first().map(String::as_str) != Some(ENTRY);
    types()
        .into_iter()
        .find(lost)
        .map_or(State::On, State::NotFirst)
}

/// Is the program of another's `.desktop` file there?
pub(super) fn starts(entry: &Path, bin_dirs: &[PathBuf]) -> bool {
    let Ok(bytes) = read_small(entry) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut group = text
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    let exec = group.find_map(|line| line.strip_prefix("Exec")?.trim_start().strip_prefix('='));
    let Some(exec) = exec else { return false };
    let exec = exec.trim_start().replace(r"\\", r"\").replace("%%", "%");
    let program = match exec.strip_prefix('"') {
        Some(quoted) => {
            let mut chars = quoted.chars();
            let mut word = String::new();
            while let Some(c) = chars.next().filter(|c| *c != '"') {
                word.extend(if c == '\\' { chars.next() } else { Some(c) });
            }
            word
        }
        None => exec
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string(),
    };
    let runs = |path: &Path| {
        std::fs::metadata(path).is_ok_and(|file| file.is_file() && file.mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runs(Path::new(&program));
    }
    bin_dirs.iter().any(|folder| runs(&folder.join(&program)))
}

/// The text of our `.desktop` file, or why this path cannot stand in it.
pub(super) fn desktop(program: &Path) -> Result<String> {
    let refused = |reason: &str| {
        let args = vec![
            ("path", encode_path(program)),
            ("reason", reason.to_string()),
        ];
        Error::new(Kind::Refused, "target_forbidden", args)
    };
    let text = program
        .to_str()
        .ok_or_else(|| refused("the name is not UTF-8"))?;
    // `env` would take a word with `=` for a variable.
    if text.contains('=') || text.contains(is_unsafe) {
        return Err(refused("the name has '=' or a control character"));
    }
    let mut quoted = String::new();
    for c in text.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    // Then once more for the file, and `%` for the field codes.
    let quoted = quoted.replace('\\', r"\\").replace('%', "%%");
    Ok(TEMPLATE.replace("@PATH@", &quoted))
}

/// The program path in our `.desktop` file; the reverse of `desktop`.
pub(super) fn program(entry: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(entry).ok()?;
    let quoted = text.lines().find_map(|line| line.strip_prefix(EXEC.0))?;
    let quoted = quoted.strip_suffix(EXEC.1)?;
    let quoted = quoted.replace("%%", "%").replace(r"\\", r"\");
    let mut chars = quoted.chars();
    let mut path = String::new();
    while let Some(c) = chars.next() {
        path.push(if c == '\\' { chars.next()? } else { c });
    }
    Some(path.into())
}
