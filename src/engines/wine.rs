//! Starts a Windows program with the host's Wine; nothing of Wine runs on the host.

use super::{Installed, Parts, missing, on_c, refused};
use crate::error::Result;
use crate::names::encode_path;
use rustix::fs::OFlags;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::Path;

/// In the prefix once it is complete; without it the prefix holds no work of the user.
pub const READY: &str = ".crcr-ready";
const DRIVER: &str = "wine/x86_64-unix/winewayland.so";

/// Runs inside the sandbox as `sh -c SCRIPT WINE TARGET ARGS`. No user value goes into the text.
///
/// Wine does not repair an interrupted creation, so an unmarked prefix is emptied under a lock.
/// The registry reaches its files only when the server ends, so the marker waits for that; the
/// program then also gets a server that knows its display.
/// `true`, not `:`, and `command exec`: a failed redirection must not end `sh` before `fail`.
fn script(prefix: &str, tmp: &str) -> String {
    let make = format!(
        r#"env -u DISPLAY -u WAYLAND_DISPLAY "$0" wineboot -i 9>&- >/dev/null 2>&1 </dev/null &&
  "${{0%/*}}/wineserver" -w 9>&- && [ -s '{prefix}/system.reg' ]"#
    );
    marking(prefix, tmp, &make)
}

/// The script around `make`, which creates the prefix, waits for its server and checks the result.
pub(super) fn marking(prefix: &str, tmp: &str, make: &str) -> String {
    let ready = format!("'{prefix}/{READY}'");
    format!(
        r#"[ -e {ready} ] && exec "$0" "$@"
fail() {{ echo 'crcr: Windows could not be prepared in this sandbox.' >&2; exit 125; }}
command exec 9>'{tmp}/.crcr-prefix' && flock 9 || fail
if [ ! -e {ready} ]; then
  trap 'exit 130' INT
  find '{prefix}' -xdev -mindepth 1 -delete &&
  {make} &&
  true >{ready} || fail
fi
exec 9>&-
exec "$0" "$@"
"#
    )
}

pub fn parts(engine: &Installed, file: &Path, args: &[OsString], _first: bool) -> Result<Parts> {
    parts_in(Path::new("/usr/bin/wine"), engine, file, args)
}

fn parts_in(wine: &Path, engine: &Installed, file: &Path, args: &[OsString]) -> Result<Parts> {
    let name = file.as_os_str().as_bytes().to_ascii_lowercase();
    let target = if name.ends_with(b".msi") {
        vec!["msiexec".into(), "/i".into(), windows_path(file)?]
    } else if name.ends_with(b".bat") {
        // Not `cmd /c`: it loses the exit code and cannot start many names.
        vec!["start".into(), "/exec".into(), windows_path(file)?]
    } else {
        vec![file.into()]
    };
    // Below `/usr` the name stays, so the distribution's own switch keeps working.
    let wine = if engine.folder == Path::new("/usr") {
        wine.to_path_buf()
    } else {
        // Outside, a link on the way may not be mounted.
        let real = wine.canonicalize().ok();
        let real = real.filter(|real| real.starts_with(&engine.folder));
        real.ok_or_else(|| missing("wine", "default"))?
    };
    let stop = encode_path(&wine.with_file_name("wineserver"));
    let script = script("/prefix", "/tmp");
    let argv = ["/usr/bin/sh", "-c", &script].map(OsString::from);
    let argv = argv.into_iter().chain([wine.into()]).chain(target);
    let env = [
        ("WINEPREFIX", "/prefix"),
        ("WINEDEBUG", "-all"),
        ("WINEDLLOVERRIDES", "winemenubuilder.exe=d"),
    ];
    Ok(Parts {
        argv: argv.chain(args.iter().cloned()).collect(),
        env: env.map(|(k, v)| (k.into(), v.into())).into(),
        stop: vec![stop, "-k".into()],
        needs_xwayland: !has_driver(&engine.folder),
        ..Parts::default()
    })
}

/// `msiexec` and `start` may read `/sandbox/...` as switches.
fn windows_path(file: &Path) -> Result<OsString> {
    if on_c(file) {
        return Ok(file.into());
    }
    let path = file.as_os_str().as_bytes();
    // A `\` would read as a folder; `msiexec` splits at quotes itself and ignores `\"`.
    if path.contains(&b'\\') || path.contains(&b'"') {
        let error = refused("engine_wrong", vec![("engine", "wine".into())]);
        return Err(error.because(r#"\ or " in the path"#));
    }
    let path = path.iter().map(|&b| if b == b'/' { b'\\' } else { b });
    Ok(OsString::from_vec(
        b"Z:".iter().copied().chain(path).collect(),
    ))
}

/// Whether `file` cannot do without a display, ADR 2.6. Never a protection.
/// On drive C: the name alone decides: the host opens nothing from it.
pub fn needs_window(file: &Path) -> bool {
    let name = file.as_os_str().as_bytes().to_ascii_lowercase();
    !name.ends_with(b".bat")
        && (name.ends_with(b".msi") || on_c(file) || !console(file).unwrap_or(false))
}

/// Whether the PE header says console. The file is hostile: two reads of a fixed size.
pub(super) fn console(file: &Path) -> io::Result<bool> {
    // Non-blocking: a FIFO must not hang the start.
    let flags = OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(file)?;
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    let mut dos = [0; 64];
    file.read_exact_at(&mut dos, 0)?;
    if !dos.starts_with(b"MZ") {
        return Ok(false);
    }
    let at = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    let mut pe = [0; 94];
    file.read_exact_at(&mut pe, at.into())?;
    // Subsystem 3, at the same place in PE32 and PE32+.
    Ok(pe.starts_with(b"PE\0\0") && pe[92..] == [3, 0])
}

/// Whether Wine can show windows without X11.
fn has_driver(folder: &Path) -> bool {
    ["lib64", "lib", "lib/x86_64-linux-gnu"].iter().any(|lib| {
        let lib = folder.join(lib);
        let deeper = std::fs::read_dir(&lib).into_iter().flatten().flatten();
        let deeper = deeper.map(|entry| entry.path());
        let mut places = [lib.clone()].into_iter().chain(deeper);
        places.any(|place| place.join(DRIVER).is_file())
    })
}

#[cfg(test)]
pub(super) mod tests;
