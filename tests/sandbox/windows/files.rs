//! Real Wine: installer packages, batch files and the question whether a program needs a window.
use super::wine::{marked, program};
use crate::sandbox::world::World;
use std::fs;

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
