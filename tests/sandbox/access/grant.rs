//! `crcr allow`: a folder outside, for one unit only.
use crate::sandbox::world::{PROBE, World};

#[test]
#[ignore = "needs a real sandbox"]
fn granted_folder_is_seen_by_its_unit_only() {
    let world = World::new("grant");
    for folder in ["", "ro/", "ro/child/", "rw/"] {
        world.program(&format!("home/Box/{folder}probe"), PROBE);
    }
    world.write("home/Docs/file", "outside");
    world.write("home/Pics/file", "picture");
    let host = ["read::@home/Docs/file", "write::@home/Docs/host"];
    assert_eq!(world.on_host(&host), ["outside", "ok"]);

    let docs = [
        "read::/access/Docs/file",
        "write::/access/Docs/file",
        "write::/access/Docs/new",
    ];
    // Before the grant there is nothing.
    let none = world.probe("home/Box/ro/probe", &docs);
    assert_eq!(none[0], "ENOENT");

    world.ok(&["tag", "@home/Box/ro/child", "no-net"]);
    world.ok(&["allow", "@home/Box/ro", "@home/Docs"]);
    world.ok(&["allow", "@home/Box/rw", "@home/Pics", "--rw"]);
    let ro = world.probe("home/Box/ro/probe", &docs);
    assert_eq!(ro, ["outside", "EROFS", "EROFS"]);
    let pics = ["read::/access/Pics/file", "write::/access/Pics/new"];
    assert_eq!(world.probe("home/Box/rw/probe", &pics), ["picture", "ok"]);
    assert_eq!(world.read("home/Pics/new"), "written\n");
    assert_eq!(world.read("home/Docs/file"), "outside");

    let away = [docs[0], pics[0], "list::/access", "read::/sandbox/ro/probe"];
    for unit in ["", "rw/", "ro/child/"] {
        let answers = world.probe(&format!("home/Box/{unit}probe"), &away);
        assert_eq!(answers[0], "ENOENT", "{unit}: {answers:?}");
        let pictures = if unit == "rw/" { "picture" } else { "ENOENT" };
        assert_eq!(answers[1], pictures, "{unit}: {answers:?}");
        if unit != "rw/" {
            let list = answers[2].as_str();
            assert!(["", "ENOENT"].contains(&list), "{unit}: {answers:?}");
        }
        // The unit with the grant is hidden from the others.
        assert_eq!(answers[3], "ENOENT", "{unit}: {answers:?}");
    }
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn no_grant_while_programs_run() {
    let world = World::new("grant-later");
    std::fs::create_dir(world.at("home/Box/a")).unwrap();
    let holder = world.hold();
    let allow = ["allow", "--json", "@home/Box/a", "@home/Docs"];
    world.run(&allow).refused(3, "running");
    let access = || walk(&world.at("config")).any(|text| text.contains("Docs"));
    assert!(!access());
    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
    world.ok(&allow);
    assert!(access());
}

fn walk(folder: &std::path::Path) -> impl Iterator<Item = String> {
    let folders = [folder.to_owned(), folder.join("crcr")];
    let files = folders.into_iter().filter_map(|at| at.read_dir().ok());
    files.flatten().flatten().filter_map(|file| {
        let path = file.path();
        path.is_file()
            .then(|| std::fs::read_to_string(path).unwrap())
    })
}
