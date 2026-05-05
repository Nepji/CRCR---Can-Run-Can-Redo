//! Starts a Windows program with the host's Wine; nothing of Wine runs on the host.

use super::{Installed, Parts, missing};
use crate::error::{Error, Result};
use crate::names::encode_path;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// In the prefix once it is complete; without it the prefix holds no work of the user.
pub const READY: &str = ".crcr-ready";
const DRIVER: &str = "wine/x86_64-unix/winewayland.so";

/// Runs inside the sandbox as `sh -c SCRIPT WINE FILE ARGS`. No user value goes into the text.
///
/// Wine does not repair an interrupted creation, so an unmarked prefix is emptied under a lock.
/// The registry reaches its files only when the server ends, so the marker waits for that; the
/// program then also gets a server that knows its display.
/// `true`, not `:`, and `command exec`: a failed redirection must not end `sh` before `fail`.
fn script(prefix: &str, tmp: &str) -> String {
    let ready = format!("'{prefix}/{READY}'");
    format!(
        r#"[ -e {ready} ] && exec "$0" "$@"
fail() {{ echo 'crcr: Windows could not be prepared in this sandbox.' >&2; exit 125; }}
command exec 9>'{tmp}/.crcr-prefix' && flock 9 || fail
if [ ! -e {ready} ]; then
  trap 'exit 130' INT
  find '{prefix}' -xdev -mindepth 1 -delete &&
  env -u DISPLAY -u WAYLAND_DISPLAY "$0" wineboot -i 9>&- >/dev/null 2>&1 </dev/null &&
  "${{0%/*}}/wineserver" -w 9>&- && [ -s '{prefix}/system.reg' ] &&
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
    let name = file.file_name().unwrap_or_default().as_bytes();
    if !name.to_ascii_lowercase().ends_with(b".exe") {
        return Err(Error::not_built());
    }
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
    let argv = argv.into_iter().chain([wine.into(), file.into()]);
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
mod tests;
