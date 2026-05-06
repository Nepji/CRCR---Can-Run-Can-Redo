//! Real Wine. A new prefix costs about 11 s and 1.6 GB, so one covers several criteria.
use crate::sandbox::world::{Compositor, Launch, World, below, xwaylands};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

const KEY: &str = r"HKCU\Software\crcrtest";

/// Copies of Wine's own programs stand for the user's.
pub(super) fn program(world: &World, to: &str, bits: u8, name: &str) {
    let arch = if bits == 32 { "i386" } else { "x86_64" };
    let from = format!("/usr/lib64/wine-wow64/wine/{arch}-windows/{name}.exe");
    fs::copy(from, world.at(to)).unwrap();
}

/// The `wine` folder of the only unit.
fn prefix(world: &World) -> PathBuf {
    let units = fs::read_dir(world.at("home/Box/.crcr/units")).unwrap();
    let all: Vec<_> = units.map(|unit| unit.unwrap().path()).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].join("wine")
}

pub(super) fn marked(world: &World) -> bool {
    let units = fs::read_dir(world.at("home/Box/.crcr/units"));
    let mut units = units.into_iter().flatten().flatten();
    units.any(|unit| unit.path().join("wine/.crcr-ready").exists())
}

/// A first `cmd.exe` that makes the file `up` and then waits for a line: `release` sends it.
#[track_caller]
fn waiting(world: &World, before: &[&str]) -> Launch {
    let _ = fs::remove_file(world.at("home/Box/up"));
    let mut command = world.crcr(&["run", "@home/Box/shell.exe", "--", "/c"]);
    command.args(before);
    command.args(["echo", "up", ">", "up", "&", "set", "/p", "x="]);
    command.stdin(Stdio::piped());
    let mut holder = world.start(command);
    holder.until("the first program", || world.exists("home/Box/up"));
    holder
}

#[track_caller]
fn release(mut holder: Launch) {
    let mut input = holder.child.stdin.take().unwrap();
    input.write_all(b"\r\n").unwrap();
    drop(input);
    let run = holder.finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
}

/// The data of the value `kept`, as `reg query` prints it.
#[track_caller]
fn kept(world: &World) -> String {
    let args = [
        "run",
        "@home/Box/registry.exe",
        "--",
        "query",
        KEY,
        "/v",
        "kept",
    ];
    world.ok(&args).out
}

fn comm(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default()
}

#[test]
#[ignore = "needs a real sandbox and Wine, about 30 s"]
fn a_console_program_runs_and_keeps_its_registry() {
    let world = World::new("wine-console");
    let odd = "home/Box/a dir/-k äöü prog.exe";
    fs::create_dir(world.at("home/Box/a dir")).unwrap();
    program(&world, odd, 64, "cmd");
    program(&world, "home/Box/shell32.exe", 32, "cmd");
    program(&world, "home/Box/registry.exe", 64, "reg");
    let odd = format!("@{odd}");

    // A1, A10: no display, output and exit code.
    let mut command = world.crcr(&["run", &odd, "--", "/c", "echo", "hello", "&", "exit", "7"]);
    command.env("WINEPREFIX", world.at("home/elsewhere"));
    let run = world.start(command).finish();
    assert_eq!(run.code(), 7, "{}{}", run.out, run.err);
    assert!(run.out.contains("hello"), "{}{}", run.out, run.err);
    assert!(run.err.contains("is being prepared"), "{}", run.err);
    world.clean();

    // A3: the prefix is the unit's own, nothing in the homes.
    let own = prefix(&world);
    assert!(own.join("system.reg").is_file() && own.join(".crcr-ready").is_file());
    assert!(!world.exists("home/elsewhere") && !world.exists("home/.wine"));
    assert!(!own.parent().unwrap().join("home/.wine").exists());

    // A2, on the same prefix.
    let args = ["run", "--json", "@home/Box/shell32.exe", "--", "/c"];
    let mut command = world.crcr(&args);
    command.args(["echo", "%PROCESSOR_ARCHITECTURE%", "&", "exit", "5"]);
    let run = world.start(command).finish();
    assert_eq!(run.code(), 5, "{}{}", run.out, run.err);
    assert!(run.err.contains("x86"), "{}{}", run.out, run.err);
    assert!(!run.out.contains("wine_first_start"), "{}", run.out);
    world.clean();

    // A4, A11: quotes, spaces and umlauts, read back after the sandbox has ended.
    let data = r#"a "b"  c\ -d $(e) ü"#;
    let add = [
        "run",
        "@home/Box/registry.exe",
        "--",
        "add",
        KEY,
        "/v",
        "kept",
        "/d",
    ];
    let mut command = world.crcr(&add);
    command.args([data, "/f"]);
    let run = world.start(command).finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    world.clean();
    let export = [
        "run",
        "@home/Box/registry.exe",
        "--",
        "export",
        KEY,
        "kept.reg",
        "/y",
    ];
    world.ok(&export);
    world.clean();
    // UTF-16 with a mark, so the console's code page plays no part.
    let bytes = fs::read(world.at("home/Box/kept.reg")).unwrap();
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|two| u16::from_le_bytes(*two));
    let text = String::from_utf16(&units.collect::<Vec<_>>()).unwrap();
    let line = r#""kept"="a \"b\"  c\\ -d $(e) ü""#;
    assert!(text.contains(line), "{text}");
}

#[test]
#[ignore = "needs a real sandbox and Wine, about 20 s"]
fn a_second_program_shares_the_server_and_the_network() {
    let world = World::new("wine-shared");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    world.ok(&["tag", "@home/Box", "no-net"]);
    let holder = waiting(&world, &[]);
    let keeper = world.keeper();
    let mut command = world.crcr(&["run", "--json", "@home/Box/shell.exe", "--"]);
    command.args(["/c", "echo", "second"]);
    let second = world.start(command).finish();
    assert_eq!(second.code(), 0, "{}{}", second.out, second.err);
    assert!(
        second.joined() && second.err.contains("second"),
        "{}",
        second.err
    );

    assert!(world.pasta().is_none());
    let all = below(keeper);
    let servers = all
        .iter()
        .filter(|&&pid| comm(pid).starts_with("wineserver"));
    assert_eq!(servers.clone().count(), 1, "{all:?}");
    // `bwrap` itself is outside; every other process sees `lo` only.
    for &pid in all.iter().filter(|&&pid| comm(pid) != "bwrap\n") {
        let Ok(table) = fs::read_to_string(format!("/proc/{pid}/net/dev")) else {
            continue;
        };
        let names: Vec<_> = table
            .lines()
            .skip(2)
            .filter_map(|l| l.split_once(':'))
            .collect();
        assert!(
            names.iter().all(|(name, _)| name.trim() == "lo"),
            "{pid}: {table}"
        );
    }
    release(holder);
    world.gone(60);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox and Wine, about 30 s"]
fn stop_leaves_nothing_and_keeps_the_registry() {
    let world = World::new("wine-stop");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    program(&world, "home/Box/registry.exe", 64, "reg");
    // With `--now` the value is only written down (M4), not promised.
    for now in [false, true] {
        let word = if now { "now" } else { "grace" };
        let add = ["reg", "add", KEY, "/v", "kept", "/d", word, "/f", "&"];
        let holder = waiting(&world, &add);
        let keeper = world.keeper();
        let all = below(keeper);
        // M4: a value written about 1 s before.
        sleep(Duration::from_secs(1));
        let start = Instant::now();
        let mut args = vec!["stop", "@home/Box"];
        if now {
            args.push("--now");
        }
        world.ok(&args);
        assert!(
            start.elapsed() < Duration::from_secs(14),
            "{:?}",
            start.elapsed()
        );
        holder.finish();
        world.clean();
        for pid in all {
            assert!(
                !Path::new(&format!("/proc/{pid}/exe")).exists(),
                "{pid} {}",
                comm(pid)
            );
        }
        let value = kept(&world);
        if now {
            println!("after --now: {value}");
        } else {
            assert!(value.contains(word), "{value}");
        }
        world.gone(60);
    }
}

#[test]
#[ignore = "needs a real sandbox and Wine, about 25 s"]
fn an_interrupted_creation_is_done_again() {
    let world = World::new("wine-interrupted");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    let args = ["run", "@home/Box/shell.exe", "--", "/c", "exit", "4"];
    let mut first = world.start(world.crcr(&args));
    let units = world.at("home/Box/.crcr/units");
    let started = || {
        let mut all = fs::read_dir(&units).into_iter().flatten().flatten();
        all.any(|unit| unit.path().join("wine/drive_c").is_dir())
    };
    first.until("the creation", started);
    world.ok(&["stop", "--now", "@home/Box"]);
    first.finish();
    world.clean();
    assert!(!prefix(&world).join(".crcr-ready").exists());

    let run = world.run(&args);
    assert_eq!(run.code(), 4, "{}{}", run.out, run.err);
    assert!(marked(&world));
    world.gone(60);
    world.clean();
}

/// Killed right after the marker: the registry is already in its files.
#[test]
#[ignore = "needs a real sandbox and Wine, about 25 s"]
fn a_marked_prefix_is_complete() {
    let world = World::new("wine-marked");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    let args = ["run", "@home/Box/shell.exe", "--", "/c", "exit", "4"];
    let mut first = world.start(world.crcr(&args));
    first.until("the marker", || marked(&world));
    let own = prefix(&world);
    for file in ["system.reg", "user.reg", "userdef.reg"] {
        let size = fs::metadata(own.join(file)).map(|meta| meta.len());
        assert!(size.unwrap_or(0) > 0, "{file}");
    }
    let keeper = rustix::process::Pid::from_raw(world.keeper()).unwrap();
    rustix::process::kill_process(keeper, rustix::process::Signal::KILL).unwrap();
    first.finish();
    world.gone(10);

    let run = world.run(&args);
    assert_eq!(run.code(), 4, "{}{}", run.out, run.err);
    assert!(!run.err.contains("is being prepared"), "{}", run.err);
    world.gone(60);
    world.clean();
}

/// The window of a first start, so also: preparing without a display leaves the program one.
#[test]
#[ignore = "needs a real sandbox, Wine and KWin, about 30 s"]
fn a_window_needs_no_x11() {
    let world = World::new("wine-window");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    program(&world, "home/Box/editor.exe", 64, "notepad");
    let compositor = Compositor::new(&world);
    let mut command = world.crcr(&["run", "@home/Box/editor.exe"]);
    command.env("WAYLAND_DISPLAY", &compositor.socket);
    let mut editor = world.start(command);
    editor.until("the marker", || marked(&world));

    // Notepad ends at once if Wine can show no window; its Wayland connection is the sign.
    let keeper = world.keeper();
    let driver = |pid: &i32| {
        let maps = fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
        maps.contains("winewayland.so")
    };
    editor.until("the Wayland driver", || below(keeper).iter().any(driver));
    sleep(Duration::from_secs(5));
    assert!(!editor.ended(), "notepad has ended: {}", editor.out());
    assert!(xwaylands(keeper).is_empty());
    // With X11 it would be `[:0]`.
    let args = [
        "run",
        "@home/Box/shell.exe",
        "--",
        "/c",
        "echo",
        "[%DISPLAY%]",
    ];
    let out = world.ok(&args).out;
    assert!(out.contains('[') && !out.contains("[:"), "{out}");
    world.ok(&["stop", "@home/Box"]);
    editor.finish();
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_linked_prefix_stops_the_start() {
    let world = World::new("wine-linked");
    world.write("home/Box/shell.exe", "MZ");
    world.write("home/Docs/kept", "1");
    // The first start of a program makes the unit; this one ends before any Wine.
    world.shell("home/Box/end", "exit 0");
    world.ok(&["run", "@home/Box/end"]);
    world.clean();
    let link = prefix(&world);
    std::os::unix::fs::symlink(world.at("home/Docs"), &link).unwrap();
    let run = world.run(&["run", "--json", "@home/Box/shell.exe"]);
    run.refused(125, "io_failed");
    assert_eq!(fs::read_dir(world.at("home/Docs")).unwrap().count(), 1);
    assert_eq!(world.read("home/Docs/kept"), "1");
}
