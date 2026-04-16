//! Folders and the command itself, changed between launches.
use crate::sandbox::world::{World, one_sandbox_at_most};
use std::fs;
use std::path::Path;
use std::process::Command;

fn copy(from: &Path, to: &Path) {
    let done = Command::new("/usr/bin/cp")
        .arg("-a")
        .args([from, to])
        .status();
    assert!(done.unwrap().success());
}

#[test]
#[ignore = "needs a real sandbox"]
fn moved_copied_and_replaced_folders() {
    let world = World::new("replaced");
    world.shell("home/Box/a/p", "echo > ran");
    world.shell("home/Box/p", "echo > ran");
    world.ok(&["tag", "@home/Box/a", "no-share"]);
    let (a, away) = (world.at("home/Box/a"), world.at("home/Docs/a"));
    let ran = "home/Box/a/ran";
    let refused = |file: &str| {
        let run = world.run(&["run", "--json", file]);
        run.refused(125, "tags_lost");
    };
    world.ok(&["run", "@home/Box/a/p"]);
    fs::remove_file(world.at(ran)).unwrap();

    fs::rename(&a, &away).unwrap();
    refused("@home/Box/p");
    assert!(!world.exists("home/Box/ran"));

    // The same files in the same place, but nobody has checked them.
    copy(&away, &a);
    refused("@home/Box/a/p");
    assert!(!world.exists(ran));

    fs::remove_dir_all(&a).unwrap();
    fs::rename(&away, &a).unwrap();
    world.ok(&["run", "@home/Box/a/p"]);
    assert!(world.exists(ran));

    // A copy of the whole sandbox has other folders than its list says.
    copy(&world.at("home/Box"), &world.at("home/Copy"));
    fs::remove_file(world.at("home/Copy/a/ran")).unwrap();
    refused("@home/Copy/a/p");
    assert!(!world.exists("home/Copy/a/ran"));
    world.ok(&["run", "@home/Box/p"]);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn home_lasts_and_belongs_to_one_unit() {
    let world = World::new("home");
    for file in ["home/Box/p", "home/Box/a/p"] {
        world.shell(file, "echo line >> ~/note; cat ~/note");
    }
    world.ok(&["tag", "@home/Box/a", "no-share"]);
    for lines in ["line\n", "line\nline\n"] {
        for file in ["@home/Box/p", "@home/Box/a/p"] {
            assert_eq!(world.ok(&["run", file]).out, lines, "{file}");
            world.clean();
        }
    }
    assert!(!world.exists("home/note"));
}

#[test]
#[ignore = "needs a real sandbox"]
fn command_replaced_while_programs_run() {
    let mut world = World::new("binary");
    let own = world.at("crcr");
    fs::copy(&world.binary, &own).unwrap();
    world.binary = own.clone();
    world.shell("home/Box/next", "echo ran >&2");
    let holder = world.hold();
    let new = world.at("crcr-new");
    fs::copy(&own, &new).unwrap();
    fs::rename(&new, &own).unwrap();

    let next = world.start(world.crcr(&["run", "--json", "@home/Box/next"]));
    let next = next.finish_while(one_sandbox_at_most);
    if next.code() == 0 {
        assert!(next.joined() && next.err.contains("ran\n"));
    } else {
        assert_eq!(next.code(), 125, "{}{}", next.out, next.err);
        assert!(!next.err.contains("ran\n"));
    }
    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
    let next = world.ok(&["run", "--json", "@home/Box/next"]);
    assert!(!next.joined() && next.err.contains("ran\n"));
}
