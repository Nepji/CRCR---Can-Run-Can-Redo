//! Programs installed on drive C: start by their Windows path. One prefix (1.6 GB) for everything.
use super::wine::{marked, program};
use crate::sandbox::world::World;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};

const PACKAGE: &str = "/usr/share/wine/gecko/wine-gecko-2.47.4-x86.msi";
const FOLDER: &str = r"C:\Program Files\Test App";
const APP: &str = r"C:\Program Files\Test App\app.exe";

/// The command as typed in `folder`.
fn typed(world: &World, folder: &str, args: &[&str]) -> Command {
    let mut command = world.crcr(args);
    command.current_dir(world.at(folder));
    command
}

fn units(world: &World) -> usize {
    fs::read_dir(world.at("home/Box/.crcr/units")).map_or(0, |all| all.count())
}

#[test]
#[ignore = "needs a real sandbox, Wine and its Gecko package in /usr/share/wine/gecko, about 60 s"]
fn a_program_on_drive_c_runs_from_its_folder() {
    let world = World::new("wine-drive-c");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    for folder in ["home/Box/plain dir", "home/Box/listed"] {
        fs::create_dir(world.at(folder)).unwrap();
    }
    world.write("home/Docs/kept", "from outside");
    world.ok(&["tag", "@home/Box", "no-net"]);
    world.ok(&["tag", "@home/Box/listed", "no-share"]);
    world.ok(&["allow", "@home/Box", "@home/Docs"]);
    let refused = |folder: &str, args: &[&str], code: &str| {
        let args = [&["run", "--json"], args].concat();
        let run = world.start(typed(&world, folder, &args)).finish();
        run.refused(125, code);
        // Not `clean`: before the first start there is no `running` file.
        world.gone(10);
    };

    // C-3, C-6: nothing is created for a refusal.
    let before = units(&world);
    refused("home/Box", &[APP], "no_drive_c");
    refused("home", &[APP], "drive_c_where");
    refused("home/Box/.crcr", &[APP], "drive_c_where");
    assert_eq!(units(&world), before);

    // The stand-in for an installer.
    let mut install = world.crcr(&["run", "@home/Box/shell.exe", "--", "/c", "md", FOLDER]);
    install.args(["&", "copy", "shell.exe", APP]);
    let run = world.start(install).finish();
    let said = format!("{}{}", run.out, run.err);
    assert!(marked(&world), "{said}");
    world.gone(60);
    let own = fs::read_dir(world.at("home/Box/.crcr/units")).unwrap();
    let own = own.map(|unit| unit.unwrap().path().join("wine/drive_c"));
    let drive = own.into_iter().find(|drive| drive.exists()).unwrap();
    let files = drive.join("Program Files/Test App");
    assert!(files.join("app.exe").is_file(), "{said}");
    let batch = "@echo off\r\necho [%~1][%~2]\r\nexit /b 6\r\n";
    fs::write(files.join("run it.BAT"), batch).unwrap();
    fs::copy(PACKAGE, files.join("g x.msi")).unwrap();
    // C-4: a planted Linux file of the same name takes no place.
    world.shell(&format!("home/Box/{APP}"), "echo planted; exit 9");

    // C-1, C-2.
    for (folder, inside) in [
        ("home/Box", "Z:\\sandbox"),
        ("home/Box/plain dir", "Z:\\sandbox\\plain dir"),
    ] {
        let args = ["run", APP, "--", "/c", "echo", "hello", "&", "cd", "&"];
        let mut command = typed(&world, folder, &args);
        command.args(["exit", "7"]);
        let run = world.start(command).finish();
        assert_eq!(run.code(), 7, "{}{}", run.out, run.err);
        let lines: Vec<_> = run.out.lines().map(str::trim).collect();
        assert!(lines.contains(&"hello"), "{}{}", run.out, run.err);
        assert!(lines.contains(&inside), "{}{}", run.out, run.err);
    }
    world.gone(60);

    // C-3: a listed folder has its own drive C:.
    let before = units(&world);
    refused("home/Box/listed", &[APP], "no_drive_c");
    assert_eq!(units(&world), before);

    // C-4, C-5.
    let linux = format!("./{APP}");
    let full = world.at("home/Box").join(APP);
    for (file, shown) in [(APP, APP), (&linux, full.to_str().unwrap())] {
        let args = ["run", "--plan", "--json", file];
        let run = world.start(typed(&world, "home/Box", &args)).finish();
        assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
        let plan = run.json("plan").unwrap();
        assert_eq!((&plan["file"], &plan["unit"]), (&shown.into(), &".".into()));
        assert_eq!(plan["engine"], "wine");
        assert_eq!(plan["limits"][0]["name"], "no-net");
        assert!(run.json("started").is_none());
    }
    world.clean();

    // C-7: only X11. The name alone decides, so a console program counts as a window.
    let bat = format!(r"{FOLDER}\run it.BAT");
    let mut command = typed(&world, "home/Box", &["run", "--json", APP]);
    command.env("DISPLAY", ":99");
    world.start(command).finish().refused(125, "x11_only");
    world.clean();
    // C-9, and the arguments of C-1.
    let mut command = typed(&world, "home/Box", &["run", &bat, "--", "a b", "c"]);
    command.env("DISPLAY", ":99");
    let run = world.start(command).finish();
    assert_eq!(run.code(), 6, "{}{}", run.out, run.err);
    assert!(run.out.contains("[a b][c]"), "{}{}", run.out, run.err);
    world.gone(60);
    let msi = format!(r"{FOLDER}\g x.msi");
    let run = world.start(typed(&world, "home/Box", &["run", &msi, "--", "/qn"]));
    let run = run.finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    world.gone(60);
    refused("home/Box", &[&format!(r"{FOLDER}\app.lnk")], "engine_wrong");

    // C-11.
    let missing = format!(r"{FOLDER}\none.exe");
    let run = world.start(typed(&world, "home/Box", &["run", &missing]));
    let run = run.finish();
    assert_ne!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(run.err.contains("none.exe"), "{}{}", run.out, run.err);
    world.gone(60);

    joins(&world);
    leads_out(&world, &drive);
}

/// C-8: the second program joins, `status` shows it, and the limits and the access hold.
#[track_caller]
fn joins(world: &World) {
    let args = ["run", APP, "--", "/c", "echo", "up", ">", "up", "&"];
    let mut command = typed(world, "home/Box", &args);
    command.args(["set", "/p", "x="]).stdin(Stdio::piped());
    let mut holder = world.start(command);
    holder.until("the first program", || world.exists("home/Box/up"));
    assert!(world.pasta().is_none());
    let args = ["run", "--json", APP, "--", "/c", "type"];
    let mut command = typed(world, "home/Box", &args);
    command.arg(r"Z:\access\Docs\kept");
    let second = world.start(command).finish();
    assert_eq!(second.code(), 0, "{}{}", second.out, second.err);
    assert!(second.joined(), "{}", second.out);
    assert!(second.err.contains("from outside"), "{}", second.err);
    let status = world.ok(&["status", "@home/Box"]).out;
    assert!(status.contains(APP), "{status}");
    holder
        .child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\r\n")
        .unwrap();
    let run = holder.finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    world.gone(60);
}

/// C-10: the last use of the prefix, its drive C: now leads to a folder of the host.
#[track_caller]
fn leads_out(world: &World, drive: &Path) {
    let to = "home/Away/Program Files/Test App";
    fs::create_dir_all(world.at(to)).unwrap();
    program(world, &format!("{to}/app.exe"), 64, "cmd");
    fs::rename(drive, drive.with_file_name("moved")).unwrap();
    symlink(world.at("home/Away"), drive).unwrap();
    let args = ["run", APP, "--", "/c", "echo", "reached", ">", "reached"];
    let run = world.start(typed(world, "home/Box", &args)).finish();
    assert_ne!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(!world.exists("home/Box/reached"));
    let entries = |path: &str| fs::read_dir(world.at(path)).unwrap().count();
    assert_eq!((entries("home/Away"), entries(to)), (1, 1));
    world.gone(60);
    world.clean();
}
