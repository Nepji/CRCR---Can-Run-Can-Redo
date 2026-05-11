use super::*;
use crate::engines::wine::tests::{header, said};
use crate::policy::forbidden::tests::{Tmp, chmod};
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::{Command, Output};

#[test]
fn what_proton_gets() {
    let tmp = Tmp::new("proton-tests", "parts");
    let odd = OsString::from_vec(b"/sandbox/-k '$(x)%\n\xff.exe".to_vec());
    let args = ["a \"b\"".into(), OsString::from_vec(b"$(y) \xff".to_vec())];
    let game = tmp.file("game.exe", header(0x20b, 2));
    let text = tmp.file("text.exe", header(0x10b, 3));
    let on_c = PathBuf::from(r"C:\text.exe");
    for (file, program, verb) in [
        (odd.clone().into(), &game, "run"),
        (odd.into(), &text, "runinprefix"),
        ("/sandbox/none.exe".into(), &tmp.at("none.exe"), "run"),
        (on_c.clone(), &on_c, "run"),
    ] {
        let made = parts(&file, program, &args).unwrap();
        let script = script("/prefix", "/tmp");
        let mut argv = ["/usr/bin/sh", "-c", &script, "/proton/proton", verb]
            .map(OsString::from)
            .to_vec();
        argv.push(file.into());
        argv.extend(args.clone());
        assert_eq!(made.argv, argv);
        let env = [
            ("WINEDLLOVERRIDES", "winemenubuilder.exe=d"),
            ("STEAM_COMPAT_DATA_PATH", "/prefix"),
            ("STEAM_COMPAT_CLIENT_INSTALL_PATH", "/home/user/.steam"),
            ("PYTHONDONTWRITEBYTECODE", "1"),
            ("PROTON_DISABLE_NVAPI", "1"),
        ];
        assert_eq!(made.env, env.map(|(k, v)| (k.into(), v.into())));
        let server = "/proton/files/bin/wineserver";
        let stop = ["/usr/bin/env", "WINEPREFIX=/prefix/pfx", server, "-k"];
        assert_eq!(made.stop, stop);
        assert!(made.mounts.is_empty() && made.needs_xwayland);
    }
    for file in ["/sandbox/a\"b.exe", "C:\\a\"b.exe"] {
        let refused = parts(Path::new(file), &game, &[]).unwrap_err();
        assert_eq!(refused.code, "engine_wrong");
    }
}

/// A made-up Proton: it notes each preparation and prints its arguments.
struct Script {
    tmp: Tmp,
    proton: PathBuf,
}

const FAKE: &str = r#"#!/bin/sh
CURRENT_PREFIX_VERSION="10.0-100"
if [ "$1" = getcompatpath ]; then
  echo "$2 ${DISPLAY-none} ${WAYLAND_DISPLAY-none}" >> "$LOG"
  mkdir "$PREFIX/pfx" && echo "$CURRENT_PREFIX_VERSION" > "$PREFIX/version"
  exit ${FAIL-0}
fi
printf '%s\n' "$@"
"#;
const SERVER: &str = r#"#!/bin/sh
[ -e "$PREFIX/.crcr-ready" ] && echo "marked too early" >> "$LOG"
[ "$*" = -w ] && [ -n "$UNSAVED" ] || echo saved > "$WINEPREFIX/system.reg"
"#;

impl Script {
    fn new(name: &str) -> Script {
        let tmp = Tmp::new("proton-tests", name);
        for folder in ["prefix", "tmp", "p/files/bin", "p/files/share/default_pfx"] {
            tmp.folder(folder);
        }
        let proton = tmp.at("p/proton");
        for (file, text) in [(&proton, FAKE), (&tmp.at("p/files/bin/wineserver"), SERVER)] {
            // By another process: a fork of a parallel test would keep it open for writing.
            let write = r#"printf %s "$1" > "$0""#;
            let mut command = Command::new("/usr/bin/sh");
            command.arg("-c").arg(write).arg(file).arg(text);
            assert!(command.status().unwrap().success());
            chmod(file, 0o755);
        }
        Script { tmp, proton }
    }

    /// Marked, and with this in the file `version`.
    fn made_by(&self, version: &[u8]) -> Output {
        self.tmp.file("prefix/.crcr-ready", "");
        self.tmp.file("prefix/version", version);
        self.run(&[])
    }

    fn run(&self, env: &[&str]) -> Output {
        let [prefix, tmp] = ["prefix", "tmp"].map(|name| self.tmp.at(name));
        let script = script(prefix.to_str().unwrap(), tmp.to_str().unwrap());
        // A check that waits for ever fails.
        let mut command = Command::new("/usr/bin/timeout");
        command.args(["10", "/usr/bin/sh", "-c", &script]);
        command.arg(&self.proton).args(["run", "a  b", "$(x)"]);
        command.env("PREFIX", prefix).env("LOG", self.tmp.at("log"));
        command.env("DISPLAY", ":9").env("WAYLAND_DISPLAY", "w");
        command.envs(env.iter().map(|name| (name, "1")));
        command.output().unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.tmp.at("log")).unwrap_or_default()
    }

    fn has(&self, name: &str) -> bool {
        self.tmp.at("prefix").join(name).exists()
    }
}

const RAN: &str = "run\na  b\n$(x)\n";

#[track_caller]
fn refused(output: &Output, with: &str) {
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(125), "{err}");
    assert!(output.stdout.is_empty());
    assert!(err.starts_with("crcr: ") && err.contains(with), "{err}");
    assert_eq!(err.lines().count(), 1, "{err}");
}

#[test]
fn creates_the_prefix_once() {
    let script = Script::new("once");
    script.tmp.file("prefix/half", "");
    // Half made by a newer one, so nothing of the user is in it.
    script.tmp.file("prefix/version", "99.0-1\n");
    assert_eq!(said(&script.run(&[])), RAN);
    assert!(script.has(".crcr-ready") && !script.has("half"));
    assert_eq!(said(&script.run(&[])), RAN);
    assert_eq!(script.log(), "/ none none\n");
}

#[test]
fn a_failed_creation_leaves_no_marker() {
    let script = Script::new("failed");
    for fault in ["FAIL", "UNSAVED"] {
        refused(&script.run(&[fault]), "could not be prepared");
        assert!(!script.has(".crcr-ready"), "{fault}");
    }
}

#[test]
fn an_older_proton_is_refused() {
    let script = Script::new("older");
    let long = "11.0-1".to_string() + &"1".repeat(1 << 20);
    for newer in ["10.1-1", "11.0-1", "100.0-1\n", &long] {
        refused(&script.made_by(newer.as_bytes()), "newer Proton");
        assert!(script.has(".crcr-ready") && script.log().is_empty());
    }
    for fine in [
        &b"10.0-100\n"[..],
        b"10.0-99",
        b"10.0-101",
        b"9.0-200",
        b"9.11-1",
        // Of another form: not compared, never executed.
        b"",
        b"GE-Proton99-1",
        b"$(touch made)",
        b"-n\n11.0-1",
        b"11.0-1 \0\xff",
        &[b'x'; 1 << 20],
    ] {
        let output = script.made_by(fine);
        assert_eq!(said(&output), RAN, "{fine:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
    // Nothing that is no file is read.
    let version = script.tmp.at("prefix/version");
    fs::remove_file(&version).unwrap();
    script.tmp.link("/dev/zero", "prefix/version");
    assert_eq!(said(&script.run(&[])), RAN);
    fs::remove_file(&version).unwrap();
    script
        .tmp
        .node("prefix/version", rustix::fs::FileType::Fifo);
    assert_eq!(said(&script.run(&[])), RAN);
    fs::remove_file(&version).unwrap();
    script.tmp.folder("prefix/version");
    assert_eq!(said(&script.run(&[])), RAN);
}

#[test]
fn a_proton_that_steam_has_not_prepared_is_refused() {
    let script = Script::new("unprepared");
    let json = script.tmp.file("p/steampipe_fixups.json", "");
    let date = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_900);
    let file = fs::File::options().write(true).open(&json).unwrap();
    file.set_modified(date).unwrap();
    let mtime = "p/files/steampipe_fixups_mtime";
    // The prefix counts for nothing here: also a marked one.
    script.tmp.file("prefix/.crcr-ready", "");
    refused(&script.run(&[]), "in Steam once");
    script.tmp.file(mtime, "1700000001.9\n");
    refused(&script.run(&[]), "in Steam once");
    for same in ["1700000000.9\n", "1700000000.9000001", "1700000000"] {
        script.tmp.file(mtime, same);
        assert_eq!(said(&script.run(&[])), RAN, "{same}");
    }
    fs::remove_dir(script.tmp.at("p/files/share/default_pfx")).unwrap();
    refused(&script.run(&[]), "in Steam once");
    let entries = fs::read_dir(script.tmp.at("prefix")).unwrap();
    assert_eq!(entries.count(), 1);
    assert!(script.log().is_empty());
}
