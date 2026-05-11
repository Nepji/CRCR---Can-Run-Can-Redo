use super::*;
use crate::engines::{Engine, needs_window};
use crate::policy::forbidden::tests::{Tmp, chmod};
use rustix::fs::{CWD, FileType, Mode, mknodat};
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

mod drive_c;

const EXE: &str = "/sandbox/a b.exe";

fn engine(folder: impl Into<PathBuf>) -> Installed {
    Installed {
        engine: Engine::Wine,
        folder: folder.into(),
    }
}

#[test]
fn a_wine_below_usr() {
    let args = [OsString::from_vec(b"-k \xff".to_vec()), "$(x)".into()];
    let usr = engine("/usr");
    let parts_of = |first| parts(&usr, Path::new(EXE), &args, first).unwrap();
    let (made, later) = (parts_of(true), parts_of(false));
    assert_eq!(made.argv, later.argv);
    let script = script("/prefix", "/tmp");
    let mut argv = ["/usr/bin/sh", "-c", &script, "/usr/bin/wine", EXE]
        .map(OsString::from)
        .to_vec();
    argv.extend(args.clone());
    assert_eq!(made.argv, argv);
    let env = [
        ("WINEPREFIX", "/prefix"),
        ("WINEDEBUG", "-all"),
        ("WINEDLLOVERRIDES", "winemenubuilder.exe=d"),
    ];
    assert_eq!(made.env, env.map(|(k, v)| (k.into(), v.into())));
    assert_eq!(made.stop, ["/usr/bin/wineserver", "-k"]);
    assert!(made.mounts.is_empty() && !made.needs_display);
}

#[test]
fn a_package_and_a_batch_get_windows_paths() {
    let usr = engine("/usr");
    let args = [OsString::from("/qn a/b")];
    let made = |name: &[u8]| {
        let file = PathBuf::from(OsString::from_vec(name.to_vec()));
        parts(&usr, &file, &args, true)
    };
    for (file, start, path) in [
        (
            &b"/sandbox/a b/\xff.MsI"[..],
            ["msiexec", "/i"],
            &b"Z:\\sandbox\\a b\\\xff.MsI"[..],
        ),
        (b"/sandbox/.BAT", ["start", "/exec"], b"Z:\\sandbox\\.BAT"),
    ] {
        let mut expected = start.map(OsString::from).to_vec();
        expected.push(OsString::from_vec(path.to_vec()));
        expected.extend(args.clone());
        assert_eq!(made(file).unwrap().argv[4..], expected);
    }
    for name in [
        &br"/sandbox/a\b.msi"[..],
        br"/sandbox/a\b/c.bat",
        br#"/sandbox/a"b.msi"#,
        br#"/sandbox/a"b/c.bat"#,
    ] {
        let refused = made(name).unwrap_err();
        assert_eq!(refused.code, "engine_wrong");
        assert_eq!(refused.detail.as_deref(), Some(r#"\ or " in the path"#));
    }
    // Only these two are rewritten.
    assert!(made(br#"/sandbox/a\"b.exe"#).is_ok());
}

/// The least of a program that `console` reads.
pub(in crate::engines) fn header(magic: u16, subsystem: u16) -> Vec<u8> {
    let mut bytes = vec![0; 64 + 94];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c] = 64;
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[64 + 24..64 + 26].copy_from_slice(&magic.to_le_bytes());
    bytes[64 + 92..].copy_from_slice(&subsystem.to_le_bytes());
    bytes
}

#[test]
fn only_a_console_program_and_a_batch_need_no_window() {
    let tmp = Tmp::new("wine-tests", "window");
    let wine = engine("/usr");
    let needs = |name: &str, bytes: &[u8]| needs_window(&wine, &tmp.file(name, bytes));
    for magic in [0x10b, 0x20b] {
        assert!(needs("gui.exe", &header(magic, 2)));
        assert!(!needs("console.EXE", &header(magic, 3)));
    }
    let console = header(0x20b, 3);
    let broken = |at: usize, with: &[u8]| {
        let mut bytes = console.clone();
        bytes[at..at + with.len()].copy_from_slice(with);
        bytes
    };
    for (case, bytes) in [
        ("empty", vec![]),
        ("short", b"MZ".to_vec()),
        ("far", broken(0x3c, &[0xff; 4])),
        ("cut", console[..console.len() - 1].to_vec()),
        ("elf", broken(0, b"\x7fELF")),
        ("signature", broken(64, b"NE")),
        ("high", broken(64 + 93, &[1])),
    ] {
        assert!(needs("odd.exe", &bytes), "{case}");
    }
    assert!(needs_window(&wine, &tmp.at("missing.exe")));
    assert!(needs("a.MSI", &console));
    assert!(!needs("a.Bat", b""));
    let native = Installed {
        engine: Engine::Native,
        ..wine.clone()
    };
    assert!(!needs_window(&native, &tmp.at("odd.exe")));

    let fifo = tmp.at("fifo.exe");
    let mode = Mode::RUSR | Mode::WUSR;
    mknodat(CWD, &fifo, FileType::Fifo, mode, 0).unwrap();
    let (said, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || said.send(needs_window(&wine, &fifo)));
    let answer = heard.recv_timeout(std::time::Duration::from_secs(5));
    assert_eq!(answer, Ok(true));
}

#[test]
fn a_wine_outside_usr() {
    let tmp = Tmp::new("wine-tests", "outside");
    let folder = PathBuf::from(OsString::from_vec(b"opt/w \xff".to_vec()));
    let real = tmp.file(folder.join("bin/wine64"), "");
    tmp.link(&real, "opt/between");
    let link = tmp.link(tmp.at("opt/between"), "usr/bin/wine");
    let own = engine(tmp.at(&folder));
    let made = parts_in(&link, &own, Path::new(EXE), &[]).unwrap();
    assert_eq!(made.argv[3], real.as_os_str());
    let server = encode_path(&real.with_file_name("wineserver"));
    assert!(server.contains("w %FF/bin/"), "{server}");
    assert_eq!(made.stop, [server, "-k".into()]);

    // Replaced since `find.rs` looked.
    fs::remove_file(&link).unwrap();
    tmp.link(tmp.file("opt/other/bin/wine", ""), "usr/bin/wine");
    let refused = parts_in(&link, &own, Path::new(EXE), &[]).unwrap_err();
    assert_eq!(refused.code, "engine_missing");
}

#[test]
fn finds_the_driver() {
    let file = "wine/x86_64-unix/winewayland.so";
    for (number, (at, found)) in [
        ("lib64", true),
        ("lib", true),
        ("lib/x86_64-linux-gnu", true),
        ("lib64/wine-wow64", true),
        ("lib64/a/b", false),
        ("share", false),
    ]
    .into_iter()
    .enumerate()
    {
        let tmp = Tmp::new("wine-tests", &format!("driver-{number}"));
        let folder = tmp.folder("w");
        assert!(!has_driver(&folder));
        tmp.file(format!("w/{at}/{file}"), "");
        assert_eq!(has_driver(&folder), found, "{at}");
        let wine = tmp.file("w/bin/wine", "");
        let made = parts_in(&wine, &engine(folder), Path::new(EXE), &[]).unwrap();
        assert_eq!(made.needs_xwayland, !found, "{at}");
    }
    let tmp = Tmp::new("wine-tests", "driver-folder");
    tmp.folder(format!("w/lib64/{file}"));
    assert!(!has_driver(&tmp.at("w")));
}

/// The script with a made-up Wine: it notes each creation and prints its arguments.
struct Script {
    tmp: Tmp,
    wine: PathBuf,
}

const FAKE: &str = r#"#!/bin/sh
if [ "$1" = wineboot ]; then
  echo "$2 ${DISPLAY-none} ${WAYLAND_DISPLAY-none}" >> "$LOG"
  : > "$PREFIX/made"
  [ -z "$HOLD" ] || { trap 'exit 0' INT; sleep 20; }
  sleep 0.3
  exit ${FAIL-0}
fi
if [ "$1" = -w ]; then
  [ -e "$PREFIX/.crcr-ready" ] && echo "marked too early" >> "$LOG"
  [ -n "$UNSAVED" ] || echo saved > "$PREFIX/system.reg"
  exit 0
fi
printf '%s\n' "$@"
"#;

impl Script {
    fn new(name: &str) -> Script {
        let tmp = Tmp::new("wine-tests", name);
        tmp.folder("prefix");
        tmp.folder("tmp");
        let wine = tmp.at("fake wine");
        // Written by another process: a fork of a parallel test would keep it open for writing.
        let write = r#"printf %s "$1" > "$0""#;
        let done = Command::new("/usr/bin/sh")
            .args(["-c".as_ref(), write.as_ref(), wine.as_os_str()])
            .arg(FAKE)
            .status();
        assert!(done.unwrap().success());
        chmod(&wine, 0o755);
        tmp.link(&wine, "wineserver");
        Script { tmp, wine }
    }

    fn command(&self, args: &[&str]) -> Command {
        let [prefix, tmp] = ["prefix", "tmp"].map(|name| self.tmp.at(name));
        let script = script(prefix.to_str().unwrap(), tmp.to_str().unwrap());
        let mut command = Command::new("/usr/bin/sh");
        command.arg("-c").arg(script).arg(&self.wine).args(args);
        command
            .env("PREFIX", prefix)
            .env("LOG", self.tmp.at("log"))
            .env("DISPLAY", ":9")
            .env("WAYLAND_DISPLAY", "w")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.tmp.at("log")).unwrap_or_default()
    }

    fn ready(&self) -> bool {
        self.tmp.at("prefix").join(READY).exists()
    }
}

#[track_caller]
pub(in crate::engines) fn said(output: &Output) -> &str {
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}: {err}", output.status);
    std::str::from_utf8(&output.stdout).unwrap()
}

/// Changed here only on purpose: Proton shares the frame.
#[test]
fn the_text_of_the_script() {
    let text = r#"[ -e '/prefix/.crcr-ready' ] && exec "$0" "$@"
fail() { echo 'crcr: Windows could not be prepared in this sandbox.' >&2; exit 125; }
command exec 9>'/tmp/.crcr-prefix' && flock 9 || fail
if [ ! -e '/prefix/.crcr-ready' ]; then
  trap 'exit 130' INT
  find '/prefix' -xdev -mindepth 1 -delete &&
  env -u DISPLAY -u WAYLAND_DISPLAY "$0" wineboot -i 9>&- >/dev/null 2>&1 </dev/null &&
  "${0%/*}/wineserver" -w 9>&- && [ -s '/prefix/system.reg' ] &&
  true >'/prefix/.crcr-ready' || fail
fi
exec 9>&-
exec "$0" "$@"
"#;
    assert_eq!(script("/prefix", "/tmp"), text);
}

#[test]
fn creates_the_prefix_once() {
    let script = Script::new("once");
    assert_eq!(said(&script.run(&["a.exe"])), "a.exe\n");
    assert!(script.ready());
    assert_eq!(said(&script.run(&["b.exe"])), "b.exe\n");
    // Without a display, once.
    assert_eq!(script.log(), "-i none none\n");
}

#[test]
fn a_failed_creation_leaves_no_marker() {
    let script = Script::new("failed");
    let output = script
        .command(&["a.exe"])
        .env("FAIL", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert_eq!(output.stdout, b"");
    let err = String::from_utf8(output.stderr).unwrap();
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(!script.ready());

    // Neither does one whose registry is not on the disk.
    let mut unsaved = script.command(&["a.exe"]);
    let output = unsaved.env("UNSAVED", "1").output().unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert!(!script.ready());

    // Neither does a lock that cannot be taken.
    fs::remove_dir_all(script.tmp.at("tmp")).unwrap();
    let output = script.run(&["a.exe"]);
    assert_eq!(output.status.code(), Some(125));
    assert!(!script.ready());
}

/// Ctrl+C reaches the whole group, and the creation may still end with success.
#[test]
fn an_interrupt_ends_the_creation() {
    let script = Script::new("interrupt");
    let mut command = script.command(&["a.exe"]);
    let child = command.env("HOLD", "1").process_group(0).spawn().unwrap();
    while !script.tmp.at("prefix/made").exists() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let group = rustix::process::Pid::from_child(&child);
    rustix::process::kill_process_group(group, rustix::process::Signal::INT).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));
    assert!(!script.ready());
}

#[test]
fn half_built_content_is_removed() {
    let script = Script::new("half");
    let kept = script.tmp.file("outside/kept", "1");
    script.tmp.file("prefix/drive_c/windows/half", "");
    script.tmp.file("prefix/.hidden", "");
    script
        .tmp
        .link(script.tmp.at("outside"), "prefix/drive_c/z:");
    script.tmp.link(&kept, "prefix/file");
    said(&script.run(&["a.exe"]));
    assert_eq!(fs::read_to_string(&kept).unwrap(), "1");
    let entries = fs::read_dir(script.tmp.at("prefix")).unwrap();
    let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, [READY, "made", "system.reg"]);
}

#[test]
fn a_ready_prefix_is_not_touched() {
    let script = Script::new("ready");
    script.tmp.file(format!("prefix/{READY}"), "");
    let kept = script.tmp.file("prefix/work", "1");
    // No lock is taken: there is no place for one.
    fs::remove_dir(script.tmp.at("tmp")).unwrap();
    assert_eq!(said(&script.run(&["a.exe"])), "a.exe\n");
    assert!(kept.exists() && script.log().is_empty());
}

#[test]
fn arguments_arrive_unchanged() {
    let script = Script::new("arguments");
    let args = [
        "/sandbox/-k a.exe",
        "a  b",
        "\"'",
        "$(exit 3)",
        "-c",
        "",
        "*",
    ];
    let expected: String = args.iter().map(|arg| format!("{arg}\n")).collect();
    // Before and after the creation.
    assert_eq!(said(&script.run(&args)), expected);
    assert_eq!(said(&script.run(&args)), expected);
}

#[test]
fn two_at_once_create_once() {
    let script = Script::new("twice");
    let start = |name| script.command(&[name]).spawn().unwrap();
    let both = [start("a"), start("b")].map(Child::wait_with_output);
    let [a, b] = both.map(|one| one.unwrap());
    assert_eq!((said(&a), said(&b)), ("a\n", "b\n"));
    assert_eq!(script.log().lines().count(), 1);
}
