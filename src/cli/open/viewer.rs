//! Which viewer shows a file (ADR 2.8). Files are only read: nothing is started, the document not opened.
use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use crate::policy::forbidden::io_failed;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LIMIT: u64 = 4 << 20;
/// Showing one of these can mean running it: by ending, then by type.
const PROGRAMS: [&str; 4] = [".exe", ".msi", ".bat", ".appimage"];
const PROGRAM_TYPES: [&str; 26] = [
    "application/x-executable",
    "application/x-pie-executable",
    "application/x-sharedlib",
    "application/x-msdownload",
    "application/x-ms-dos-executable",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/x-ms-ne-executable",
    "application/vnd.microsoft.portable-executable",
    "application/x-msi",
    "application/x-bat",
    "application/x-powershell",
    "text/vbscript",
    "text/vbscript.encode",
    "text/jscript.encode",
    "text/x-ms-regedit",
    "application/x-ms-shortcut",
    "application/x-mswinurl",
    "application/x-desktop",
    "application/java-archive",
    "application/x-java-jnlp-file",
    "application/vnd.appimage",
    "application/x-iso9660-appimage",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-fishscript",
];
/// As the first word of a viewer they would read the file as commands, or start what it names.
const SHELLS: [&str; 3] = ["sh", "bash", "env"];

struct Places {
    usr: PathBuf,
    etc: PathBuf,
    config: Option<PathBuf>,
}

/// The argument list of the user's default viewer for `file`, which is resolved.
pub fn choose(file: &Path) -> Result<Vec<OsString>> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let places = Places {
        usr: "/usr".into(),
        etc: "/etc/xdg".into(),
        config: absolute("XDG_CONFIG_HOME").or_else(|| Some(std::env::home_dir()?.join(".config"))),
    };
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    choose_in(&places, &desktops, file)
}

fn choose_in(places: &Places, desktops: &str, file: &Path) -> Result<Vec<OsString>> {
    let meta = file.metadata().map_err(|error| io_failed(file, error))?;
    let name = file.file_name().filter(|_| meta.is_file());
    let Some(name) = name else {
        let args = vec![("path", encode_path(file))];
        return Err(Error::new(Kind::Refused, "not_a_file", args));
    };
    let use_run = || {
        let args = vec![("file", encode_path(file))];
        Error::new(Kind::Refused, "use_run", args)
    };
    let lower = name.as_bytes().to_ascii_lowercase();
    if PROGRAMS.iter().any(|end| lower.ends_with(end.as_bytes())) {
        return Err(use_run());
    }
    let mime = places.usr.join("share/mime");
    let Some(kind) = kind(&read(&mime.join("globs2")), &lower) else {
        let program = meta.permissions().mode() & 0o111 != 0;
        return Err(if program {
            use_run()
        } else {
            no_viewer("its name shows no known type")
        });
    };
    let program = |kind: &str| PROGRAM_TYPES.contains(&kind);
    if program(&kind) {
        return Err(use_run());
    }
    let mut types = types(&read(&mime.join("subclasses")), kind);
    types.retain(|kind| !program(kind));
    let entry = default(places, desktops, &types)?;
    let mut inside = OsString::from("/sandbox/");
    inside.push(name);
    command(places, &entry, &inside)
}

fn no_viewer(reason: impl Into<String>) -> Error {
    Error::new(Kind::Refused, "no_viewer", vec![("reason", reason.into())])
}

/// A missing or unreadable file is an empty one.
fn read(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    // Non-blocking: a FIFO must not hang the command.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path);
    if let Ok(file) = file
        && file.metadata().is_ok_and(|meta| meta.is_file())
        && file.take(LIMIT).read_to_end(&mut bytes).is_err()
    {
        bytes.clear();
    }
    bytes
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &str> {
    let lines = bytes.split(|&byte| byte == b'\n');
    let lines = lines.filter_map(|line| std::str::from_utf8(line).ok());
    lines.map(str::trim).filter(|line| !line.starts_with('#'))
}

/// The type of the name (lower case) by `globs2`: highest weight, longest pattern, first line.
fn kind(globs: &[u8], name: &[u8]) -> Option<String> {
    let mut best: Option<((u32, usize), &str)> = None;
    for line in lines(globs) {
        let mut parts = line.split(':');
        let (Some(weight), Some(kind), Some(glob)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(weight) = weight.parse() else {
            continue;
        };
        let text = glob.strip_prefix('*').unwrap_or(glob);
        // Other patterns are few and rare.
        if text.contains(['*', '?', '[']) {
            continue;
        }
        let text = text.to_ascii_lowercase();
        let fits = if glob.starts_with('*') {
            name.ends_with(text.as_bytes())
        } else {
            name == text.as_bytes()
        };
        let rank = (weight, glob.len());
        if fits && best.is_none_or(|(best, _)| rank > best) {
            best = Some((rank, kind));
        }
    }
    best.map(|(_, kind)| kind.to_string())
}

/// The type, its parents (nearest first, each once), and plain text for any text.
fn types(subclasses: &[u8], kind: String) -> Vec<String> {
    let mut all = vec![kind];
    let mut next = 0;
    while let Some(child) = all.get(next).cloned() {
        for line in lines(subclasses) {
            if let Some((one, parent)) = line.split_once(' ')
                && one == child
                && !all.iter().any(|seen| seen == parent)
            {
                all.push(parent.into());
            }
        }
        next += 1;
    }
    if all[0].starts_with("text/") && !all.iter().any(|seen| seen == "text/plain") {
        all.push("text/plain".into());
    }
    all
}

/// The values of `key` in `[section]`.
fn value<'a>(bytes: &'a [u8], section: &'a str, key: &'a str) -> Option<&'a str> {
    let mut there = false;
    lines(bytes).find_map(|line| {
        if let Some(header) = line.strip_prefix('[') {
            there = header.strip_suffix(']') == Some(section);
            return None;
        }
        let (name, value) = line.split_once('=')?;
        (there && name.trim_end() == key).then(|| value.trim_start())
    })
}

fn list(text: &str) -> impl Iterator<Item = &str> {
    text.split(';').map(str::trim).filter(|one| !one.is_empty())
}

/// Only a plain name: no path leads elsewhere.
fn plain(name: &str) -> bool {
    let fine = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    name.len() > ".desktop".len() && name.ends_with(".desktop") && name.bytes().all(fine)
}

/// The entry that the user's lists name for the first type that has a default. There is no other
/// choice: without one, any installed program would be picked for the user, a browser among them.
fn default(places: &Places, desktops: &str, types: &[String]) -> Result<Vec<u8>> {
    let apps = places.usr.join("share/applications");
    let desktops: Vec<String> = (desktops.split(':'))
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .map(str::to_ascii_lowercase)
        .collect();
    let folders = [places.config.as_deref(), Some(&places.etc), Some(&apps)];
    let lists: Vec<Vec<u8>> = (folders.into_iter().flatten())
        .flat_map(|folder| {
            let own = desktops.iter().map(|d| format!("{d}-mimeapps.list"));
            let all = own.chain(["mimeapps.list".into()]);
            all.map(|name| read(&folder.join(name))).collect::<Vec<_>>()
        })
        .collect();
    for kind in types {
        let mut removed = HashSet::new();
        for file in &lists {
            let gone = value(file, "Removed Associations", kind);
            removed.extend(gone.into_iter().flat_map(list));
            let Some(entry) = value(file, "Default Applications", kind) else {
                continue;
            };
            let mut named = list(entry)
                .filter(|name| !removed.contains(name))
                .peekable();
            if named.peek().is_none() {
                continue;
            }
            let hidden = |bytes: &[u8]| value(bytes, "Desktop Entry", "Hidden") == Some("true");
            let found = named.filter(|name| plain(name)).find_map(|name| {
                let bytes = read(&apps.join(name));
                (!bytes.is_empty() && !hidden(&bytes)).then_some(bytes)
            });
            // What the user chose is never silently replaced.
            return found.ok_or_else(|| {
                let entry = encode_path(Path::new(entry.trim_end_matches(';')));
                no_viewer(format!("{entry} is not in /usr/share/applications"))
            });
        }
    }
    Err(no_viewer(format!("no default is set for {}", types[0])))
}

/// The argument list of the entry, with `file` for its file code.
fn command(places: &Places, entry: &[u8], file: &OsStr) -> Result<Vec<OsString>> {
    let get = |key| value(entry, "Desktop Entry", key);
    if get("Type") != Some("Application") {
        return Err(no_viewer("its default is not an application"));
    }
    if get("Terminal") == Some("true") {
        return Err(no_viewer("it needs a terminal"));
    }
    let words = get("Exec").and_then(split);
    let Some(words) = words.filter(|words| words.first().is_some_and(|w| !w.is_empty())) else {
        return Err(no_viewer("its command cannot be read"));
    };
    let first = Path::new(&words[0]);
    let shell = |name: &OsStr| SHELLS.iter().any(|shell| name == *shell);
    if first.file_name().is_some_and(shell) {
        return Err(no_viewer("its command starts a shell"));
    }
    let program = program(places, first)?;
    let title = unescape(get("Name").unwrap_or_default()).unwrap_or_default();
    let mut argv = vec![program.into_os_string()];
    let mut takes = false;
    for word in &words[1..] {
        if matches!(word.as_str(), "%f" | "%F" | "%u" | "%U") {
            argv.push(file.to_os_string());
            takes = true;
            continue;
        }
        let Some(plain) = expand(word, &title) else {
            return Err(no_viewer("its command cannot be read"));
        };
        // A word that was only a code is gone; a written empty word stays.
        if !plain.is_empty() || word.is_empty() {
            argv.push(OsString::from_vec(plain.into_bytes()));
        }
    }
    if !takes {
        return Err(no_viewer("it takes no file"));
    }
    Ok(argv)
}

/// Looked for as inside; what it resolves to must lie below `/usr`. The path stays unresolved, as
/// some programs look at their own name.
fn program(places: &Places, word: &Path) -> Result<PathBuf> {
    let path = if word.is_absolute() {
        Some(word.into())
    } else {
        let folders = ["bin", "sbin"].map(|folder| places.usr.join(folder).join(word));
        let plain = word.components().count() == 1;
        folders.into_iter().find(|path| plain && path.exists())
    };
    let runs = |path: &PathBuf| {
        let (Ok(real), Ok(usr)) = (path.canonicalize(), places.usr.canonicalize()) else {
            return false;
        };
        let meta = real.metadata();
        real.starts_with(usr)
            && meta.is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    path.filter(runs)
        .ok_or_else(|| no_viewer(format!("{} does not run from /usr", encode_path(word))))
}

/// The escapes of any text value. None: it ends in the middle of one.
fn unescape(value: &str) -> Option<String> {
    let mut text = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next()? {
            's' => text.push(' '),
            'n' => text.push('\n'),
            't' => text.push('\t'),
            'r' => text.push('\r'),
            '\\' => text.push('\\'),
            other => text.extend(['\\', other]),
        }
    }
    Some(text)
}

/// `Exec` as the specification splits it; no shell. None: it is broken.
fn split(exec: &str) -> Option<Vec<String>> {
    // First the escapes of any text value, then those of quotes.
    let text = unescape(exec)?;
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted && chars.peek().is_some_and(|c| "\"`$\\".contains(*c)) => {
                word.get_or_insert_default().extend(chars.next());
            }
            ' ' | '\t' | '\n' if !quoted => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    (!quoted).then_some(words)
}

/// Codes inside a word: `%%` is `%`, `%c` the entry's name, the others vanish. None: a file code or
/// no code at all.
fn expand(word: &str, title: &str) -> Option<String> {
    let mut plain = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            plain.push(c);
            continue;
        }
        match chars.next()? {
            '%' => plain.push('%'),
            'c' => plain.push_str(title),
            'i' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' => {}
            _ => return None,
        }
    }
    Some(plain)
}

#[cfg(test)]
mod tests;
