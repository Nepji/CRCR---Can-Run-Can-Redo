//! A Windows program updates files in a pinned folder, ADR 3.13. `ReplaceFile` is not tested here.
use super::wine::program;
use crate::sandbox::world::World;
use std::fs;
use std::os::unix::fs::MetadataExt;

#[test]
#[ignore = "needs a real sandbox and Wine, about 25 s"]
fn an_update_by_rename_works_in_a_pinned_folder() {
    let world = World::new("wine-replace");
    program(&world, "home/Box/shell.exe", 64, "cmd");
    world.write("home/Box/app/data", "old");
    world.write("home/Box/app/new", "new");
    fs::create_dir(world.at("home/Box/free")).unwrap();
    let inode = |path| fs::metadata(world.at(path)).unwrap().ino();
    let new = inode("home/Box/app/new");
    let tag = world.ok(&["tag", "@home/Box/app", "no-net"]);
    let said = format!("{}{}", tag.out, tag.err);
    assert!(said.contains("replacing files"), "{said}");

    // The two folder moves show that `app` is pinned and that a move of a folder works.
    let mut command = world.crcr(&["run", "@home/Box/shell.exe", "--", "/c"]);
    command.args(["move", "/y", r"app\new", r"app\data", "&"]);
    command.args(["move", "app", "gone", "&", "move", "free", "moved"]);
    let run = world.start(command).finish();
    let said = format!("{}{}", run.out, run.err);
    assert_eq!(world.read("home/Box/app/data"), "new", "{said}");
    assert!(!world.exists("home/Box/app/new"), "{said}");
    assert_eq!(inode("home/Box/app/data"), new, "{said}");
    assert!(world.exists("home/Box/app") && !world.exists("home/Box/gone"));
    assert!(world.exists("home/Box/moved"), "{said}");
    world.gone(60);
    world.clean();
}
