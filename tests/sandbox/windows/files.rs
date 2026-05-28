//! Real Wine: installer packages, batch files and the question whether a program needs a window.
use super::wine::{marked, program};
use crate::sandbox::world::{Compositor, Launch, Run, World, below};
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

const PACKAGE: &str = "/usr/share/wine/gecko/wine-gecko-2.47.4-x86.msi";

#[test]
#[ignore = "needs a real sandbox, Wine and its Gecko package in /usr/share/wine/gecko, about 60 s"]
fn batch_files_and_packages_start_and_only_windows_need_a_desktop() {
    let world = World::new("wine-files");
    fs::create_dir(world.at("home/Box/a dir")).unwrap();
    program(&world, "home/Box/shell.exe", 64, "cmd");
    program(&world, "home/Box/editor.exe", 64, "notepad");
    let batch = "@echo off\r\necho [%~1][%~2]\r\nexit /b 6\r\n";
    world.write("home/Box/a dir/run it.BAT", batch);
    fs::copy(PACKAGE, world.at("home/Box/a dir/g x.MSI")).unwrap();
    world.write("home/Box/a dir/damaged.msi", "not a package");

    // Only X11: `DISPLAY` set, no Wayland.
    let x11 = |args: &[&str]| {
        let mut command = world.crcr(args);
        command.env("DISPLAY", ":99");
        world.start(command).finish()
    };
    // B3: refused before any prefix.
    for file in ["@home/Box/editor.exe", "@home/Box/a dir/g x.MSI"] {
        x11(&["run", "--json", file]).refused(125, "x11_only");
        world.clean();
    }
    let units = fs::read_dir(world.at("home/Box/.crcr/units"));
    let mut units = units.into_iter().flatten().flatten();
    assert!(!units.any(|unit| unit.path().join("wine").exists()));

    // B3: a console program and a batch file start. B1: exit code and arguments.
    let run = x11(&["run", "@home/Box/shell.exe", "--", "/c", "exit", "3"]);
    assert_eq!(run.code(), 3, "{}{}", run.out, run.err);
    assert!(marked(&world));
    let run = x11(&["run", "@home/Box/a dir/run it.BAT", "--", "a b", "c"]);
    assert_eq!(run.code(), 6, "{}{}", run.out, run.err);
    assert!(run.out.contains("[a b][c]"), "{}{}", run.out, run.err);

    // B2: `msiexec` opens the package; a damaged one shows that the code is its own.
    world.ok(&["run", "@home/Box/a dir/g x.MSI", "--", "/qn"]);
    let run = world.run(&["run", "@home/Box/a dir/damaged.msi", "--", "/qn"]);
    assert_ne!(run.code(), 0, "{}{}", run.out, run.err);
    world.gone(60);
    world.clean();
}

/// Variables of the caller's session; none: it comes from no desktop.
type Session<'a> = &'a [(&'a str, &'a Path)];

fn from(world: &World, session: Session, args: &[&str]) -> Launch {
    let mut command = world.crcr(args);
    command.envs(session.iter().copied());
    command.current_dir(world.at("home/Box"));
    world.start(command)
}

/// `holder.exe`, a copy of `cscript.exe`, sleeps longer than the test waits.
#[track_caller]
fn holding(world: &World, session: Session) -> Launch {
    let mut holder = from(world, session, &["run", "holder.exe", "--", "hold.vbs"]);
    let named = |pid| fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    holder.until("the first program", || {
        !world.sockets().is_empty()
            && (below(world.keeper()).into_iter()).any(|pid| named(pid).trim() == "holder.exe")
    });
    sleep(Duration::from_secs(2));
    assert!(!holder.ended(), "{}", holder.out());
    holder
}

#[track_caller]
fn stop(world: &World, holder: Launch) {
    world.ok(&["stop", "@home/Box"]);
    holder.finish();
    world.gone(60);
    world.clean();
}

/// `silent.exe`, a copy of `regedit.exe`: a window program that ends by itself without showing one.
fn export(world: &World, session: Session, json: &[&str]) -> Run {
    let key = r"HKEY_CURRENT_USER\Software\Wine";
    let args = [
        &["run"],
        json,
        &["silent.exe", "--", "/e", "silent.reg", key],
    ]
    .concat();
    from(world, session, &args).finish()
}

#[track_caller]
fn exports(world: &World, session: Session) {
    let run = export(world, session, &["--json"]);
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(run.joined());
    assert!(world.exists("home/Box/silent.reg"));
    fs::remove_file(world.at("home/Box/silent.reg")).unwrap();
}

/// 0039: R1, R2, R3.
#[test]
#[ignore = "needs a real sandbox, Wine and kwin_wayland, about 60 s"]
fn a_window_program_joins_only_where_it_could_start() {
    let world = World::new("wine-join-window");
    program(&world, "home/Box/holder.exe", 64, "cscript");
    program(&world, "home/Box/silent.exe", 64, "regedit");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    world.write("home/Box/hold.vbs", "WScript.Sleep 600000\r\n");
    world.write("home/Box/six.BAT", "@exit /b 6\r\n");
    let x11: Session = &[("DISPLAY", Path::new(":99"))];

    // R1.
    let mut holder = holding(&world, x11);
    export(&world, x11, &["--json"]).refused(125, "x11_only");
    let run = export(&world, x11, &[]);
    assert_eq!(run.code(), 125, "{}{}", run.out, run.err);
    let cause = "the sandbox is already running without a display";
    assert!(run.err.contains(cause), "{}", run.err);
    assert!(!world.exists("home/Box/silent.reg"));
    assert!(!holder.ended());
    exports(&world, &[]);
    let shell = ["run", "--json", "shell.exe", "--", "/c", "exit", "3"];
    let run = from(&world, x11, &shell).finish();
    assert_eq!(run.code(), 3, "{}{}", run.out, run.err);
    assert!(run.joined());
    let run = from(&world, x11, &["run", "six.BAT"]).finish();
    assert_eq!(run.code(), 6, "{}{}", run.out, run.err);
    assert!(!holder.ended());
    stop(&world, holder);

    let compositor = Compositor::new(&world);
    let wayland: Session = &[("WAYLAND_DISPLAY", &compositor.socket)];
    // R2: without a session of its own the first program leaves nothing to refuse with.
    let holder = holding(&world, &[]);
    exports(&world, wayland);
    exports(&world, &[]);
    stop(&world, holder);

    // R3: the display is the one of the running sandbox.
    let holder = holding(&world, wayland);
    exports(&world, x11);
    stop(&world, holder);
}
