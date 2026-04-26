//! What the system must offer. Without it nothing runs, and the same launch works with it.
use crate::sandbox::world::World;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

fn world(name: &str) -> World {
    let world = World::new(name);
    world.shell("home/Box/p", "echo > ran");
    world
}

#[track_caller]
fn works(world: &World) {
    assert!(!world.exists("home/Box/ran"), "the program ran");
    world.ok(&["run", "@home/Box/p"]);
    assert!(world.exists("home/Box/ran"));
}

#[test]
#[ignore = "needs a real sandbox"]
fn runtime_folder_missing_or_open_to_others() {
    let world = world("runtime");
    let run = || world.crcr(&["run", "--json", "@home/Box/p"]);
    let mut unset = run();
    unset.env_remove("XDG_RUNTIME_DIR");
    let mut missing = run();
    missing.env("XDG_RUNTIME_DIR", world.at("nowhere"));
    for command in [unset, missing] {
        let run = world.start(command).finish();
        run.refused(125, "no_runtime_dir");
    }
    fs::set_permissions(world.at("run"), Permissions::from_mode(0o755)).unwrap();
    world.start(run()).finish().refused(125, "no_runtime_dir");
    fs::set_permissions(world.at("run"), Permissions::from_mode(0o700)).unwrap();
    works(&world);
}

#[test]
#[ignore = "needs a real sandbox"]
fn runtime_folder_read_only() {
    let world = world("readonly");
    let empty = world.at("run");
    fs::remove_dir_all(&empty).unwrap();
    fs::create_dir(&empty).unwrap();
    fs::set_permissions(&empty, Permissions::from_mode(0o700)).unwrap();
    let bound = |how: &str, args: &[&str]| {
        let outer = ["--dev-bind", "/", "/", how, "@run", "@run", "--"];
        let mut command = world.command("/usr/bin/bwrap", &outer);
        command.arg(&world.binary).args(world.crcr(args).get_args());
        world.start(command).finish()
    };
    let run = bound("--ro-bind", &["run", "--json", "@home/Box/p"]);
    run.refused(125, "io_failed");
    let stop = bound("--ro-bind", &["stop", "--json", "@home/Box"]);
    stop.refused(5, "io_failed");
    // The outer `bwrap` itself is not what fails.
    let tag = bound("--bind", &["tag", "@home/Box", "no-net"]);
    assert_eq!(tag.code(), 0, "{}{}", tag.out, tag.err);
    works(&world);
}

/// Not with a parent `bwrap --disable-userns`: there the files of root belong to nobody, and `crcr` refuses the tools
/// before it tries them. A filter refuses the calls instead, as a system without user namespaces does. It needs
/// `no_new_privs`, and with that there is no internet.
#[test]
#[ignore = "needs a real sandbox"]
fn no_user_namespaces() {
    let world = world("userns");
    let filter = include_str!("../../probes/no_userns.py");
    let under = |mode: &str| {
        let mut command = world.command("/usr/bin/python3", &["-c", filter, mode]);
        command.arg(&world.binary);
        command.args(world.crcr(&["run", "--json", "@home/Box/p"]).get_args());
        world.start(command).finish()
    };
    under("allow").refused(125, "net_failed");
    world.ok(&["tag", "@home/Box", "no-net"]);
    let refused = under("refuse").refused(125, "no_system");
    println!("{refused}");
    assert!(!refused["text"].as_str().unwrap().contains("not found"));
    assert!(!world.exists("home/Box/ran"), "the program ran");

    let run = under("allow");
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(world.exists("home/Box/ran"));
    world.clean();
}
