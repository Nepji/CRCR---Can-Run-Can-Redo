//! Starts a Windows program with an installed Proton, without Steam and its container.

use super::{Parts, on_c, refused, wine};
use crate::error::Result;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Runs inside the sandbox as `sh -c SCRIPT /proton/proton VERB FILE ARGS`.
///
/// Proton would delete the registry of a prefix that a newer one made, and a Proton that Steam has
/// not prepared would write into its own folder, which is read-only here. Both are refused first.
/// `/prefix/version` is hostile: a bounded read, and only a line of the known form counts. A Proton
/// or a prefix with a version of another form is not compared. As in Proton, what follows `-` does
/// not count.
fn script(prefix: &str, tmp: &str) -> String {
    let ready = wine::READY;
    let checks = format!(
        r#"refuse() {{ echo "crcr: $1" >&2; exit 125; }}
unprepared='Steam has not prepared this Proton yet. Start a game with it in Steam once.'
[ -d "${{0%/*}}/files/share/default_pfx" ] || refuse "$unprepared"
if [ -e "${{0%/*}}/steampipe_fixups.json" ]; then
  kept=$(head -n 1 "${{0%/*}}/files/steampipe_fixups_mtime" 2>/dev/null)
  [ "${{kept%%.*}}" = "$(stat -L -c %Y "${{0%/*}}/steampipe_fixups.json")" ] || refuse "$unprepared"
fi
if [ -e '{prefix}/{ready}' ] && [ -f '{prefix}/version' ]; then
  form='([0-9]+\.[0-9]+)-[0-9]+'
  own=$(LC_ALL=C sed -En "s/^CURRENT_PREFIX_VERSION=\"$form\"\$/\1/p" "$0")
  old=$(head -c 64 '{prefix}/version' 2>/dev/null | LC_ALL=C sed -En "1s/^$form\$/\1/p")
  [ -z "$own" ] || [ -z "$old" ] || printf '%s\n' "$old" "$own" | sort -V -C ||
    refuse 'A newer Proton was used in this sandbox. Use that one or a newer one.'
fi
"#
    );
    // Not `run wineboot`: that hides a failed Wine.
    let make = format!(
        r#"env -u DISPLAY -u WAYLAND_DISPLAY "$0" getcompatpath / 9>&- >/dev/null 2>&1 </dev/null &&
  WINEPREFIX='{prefix}/pfx' "${{0%/*}}/files/bin/wineserver" -w 9>&- &&
  [ -s '{prefix}/pfx/system.reg' ] && [ -s '{prefix}/version' ]"#
    );
    checks + &wine::marking(prefix, tmp, &make)
}

/// `program`: the file on the host, or the one on drive C:, which the host does not open.
pub fn parts(file: &Path, program: &Path, args: &[OsString]) -> Result<Parts> {
    // With such a name `run` ends with 0 and starts nothing.
    if file.as_os_str().as_bytes().contains(&b'"') {
        let error = refused("engine_wrong", vec![("engine", "proton".into())]);
        return Err(error.because(r#"" in the path"#));
    }
    // `run` loses the text of a console program, `runinprefix` what Proton sets for games.
    let console = !on_c(program) && wine::console(program).unwrap_or(false);
    let verb = if console { "runinprefix" } else { "run" };
    let script = script("/prefix", "/tmp");
    let argv = ["/usr/bin/sh", "-c", &script, "/proton/proton", verb].map(OsString::from);
    let env = [
        ("WINEDLLOVERRIDES", "winemenubuilder.exe=d"),
        ("STEAM_COMPAT_DATA_PATH", "/prefix"),
        ("STEAM_COMPAT_CLIENT_INSTALL_PATH", "/home/user/.steam"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        // Else it puts NVIDIA's libraries into the prefix wherever that driver is loaded.
        ("PROTON_DISABLE_NVAPI", "1"),
    ];
    // Only Proton's script knows the prefix otherwise.
    let stop = [
        "/usr/bin/env",
        "WINEPREFIX=/prefix/pfx",
        "/proton/files/bin/wineserver",
        "-k",
    ];
    let argv = argv.into_iter().chain([file.into()]);
    Ok(Parts {
        argv: argv.chain(args.iter().cloned()).collect(),
        env: env.map(|(k, v)| (k.into(), v.into())).into(),
        stop: stop.map(String::from).into(),
        needs_xwayland: true,
        ..Parts::default()
    })
}

#[cfg(test)]
mod tests;
