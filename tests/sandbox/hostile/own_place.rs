//! A copy of `crcr` outside `/usr`, and the ways a program could get to change it (ADR-0002 3.2).
use crate::sandbox::world::{Run, World};
use std::fs;
use std::path::PathBuf;

/// The world with its tool copied, not linked, to `place`; `ROOT/Box` exists already.
fn copy(name: &str, place: &str) -> (World, PathBuf) {
    let mut world = World::new(name);
    let installed = world.binary.clone();
    let own = world.at(place);
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::copy(&installed, &own).unwrap();
    world.binary = own;
    (world, installed)
}

#[track_caller]
fn refused(run: Run, exit: i32, text: &str) {
    assert_eq!(run.code(), exit, "{}{}", run.out, run.err);
    assert!(run.err.contains(text), "{}{}", run.out, run.err);
}

#[test]
#[ignore = "needs a real sandbox"]
fn nothing_gets_write_access_to_the_tool() {
    let (world, _) = copy("own-rules", "tools/crcr");
    fs::create_dir(world.at("tools/qt")).unwrap();
    world.write("home/Box/file", "text");
    let there = "crcr itself lies there";
    for args in [
        &["init", "@tools"][..],
        &["init", "@tools/qt"],
        &["allow", "@home/Box", "@tools", "--rw"],
        &["allow", "@home/Box", "@tools/crcr"],
        &["take-out", "@home/Box/file", "--to", "@tools/qt"],
    ] {
        refused(world.run(args), 3, there);
    }
    assert!(!world.exists("tools/.crcr") && !world.exists("tools/qt/.crcr"));
    assert!(!world.exists("tools/qt/file"));
    for name in ["crcr-gui", "qt"] {
        world.write(&format!("home/Box/{name}"), "text");
        let file = format!("@home/Box/{name}");
        let run = world.run(&["take-out", &file, "--to", "@tools"]);
        refused(run, 3, "crcr lies in");
    }
    assert!(!world.exists("tools/crcr-gui"));
    world.ok(&["take-out", "@home/Box/file", "--to", "@tools"]);
    assert!(world.exists("tools/file"));
    assert!(!world.read("config/crcr/access.toml").contains("grant"));
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_sandbox_beside_the_tool_works() {
    let (world, _) = copy("own-beside", "home/tools/crcr");
    world.ok(&["init", "@home/tools/Box"]);
    world.shell(
        "home/tools/Box/p",
        "echo ran; [ -w /run/crcr ] || echo kept",
    );
    let before = fs::read(&world.binary).unwrap();
    let run = world.ok(&["run", "@home/tools/Box/p"]);
    assert_eq!(run.out, "ran\nkept\n", "{}", run.err);
    assert_eq!(fs::read(&world.binary).unwrap(), before);
}

#[test]
#[ignore = "needs a real sandbox"]
fn write_access_from_another_copy_stops_this_one() {
    let (mut world, installed) = copy("own-grant", "tools/crcr");
    let own = std::mem::replace(&mut world.binary, installed);
    world.ok(&["allow", "@home/Box", "@tools", "--rw"]);
    world.binary = own;
    world.shell("home/Box/p", "echo ran > mark");
    refused(world.run(&["run", "@home/Box/p"]), 125, "crcr lies in");
    refused(
        world.run(&["run", "--plan", "@home/Box/p"]),
        125,
        "crcr lies in",
    );
    refused(world.run(&["engine", "--list"]), 3, "crcr lies in");
    assert!(!world.exists("home/Box/mark"));
    for args in [&["status"][..], &["stop", "@home/Box"], &["--version"]] {
        world.ok(args);
    }
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_tool_moved_into_a_sandbox_only_stops() {
    let (mut world, _) = copy("own-moved", "tools/crcr");
    let holder = world.hold();
    fs::rename(world.at("tools"), world.at("home/Box/tools")).unwrap();
    world.binary = world.at("home/Box/tools/crcr");
    world.shell("home/Box/p", "echo ran > mark");
    refused(world.run(&["run", "@home/Box/p"]), 125, "crcr lies in");
    assert!(!world.exists("home/Box/mark"));
    world.ok(&["stop", "@home/Box"]);
    holder.finish();
    world.clean();
}

/// Nothing is above or known there, so only the launch can tell.
#[test]
#[ignore = "needs a real sandbox"]
fn a_sandbox_moved_into_the_tool_is_refused() {
    let (world, installed) = copy("own-root", "tools/crcr");
    world.shell("home/Box/p", "echo ran > mark");
    fs::create_dir(world.at("tools/qt")).unwrap();
    fs::rename(world.at("home/Box"), world.at("tools/qt/Box")).unwrap();
    let program = "@tools/qt/Box/p";
    refused(world.run(&["run", program]), 125, "crcr itself lies there");
    assert!(!world.exists("tools/qt/Box/mark"));
    // The same folder is fine for a copy that lies elsewhere.
    let run = world.command(installed, &["run", program]);
    assert_eq!(world.start(run).finish().code(), 0);
    assert!(world.exists("tools/qt/Box/mark"));
    world.gone(10);
}
