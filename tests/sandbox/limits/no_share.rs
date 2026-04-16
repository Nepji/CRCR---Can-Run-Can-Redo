//! `no-share`: neighbours do not see each other.
use crate::sandbox::world::{PROBE, World};

#[test]
#[ignore = "needs a real sandbox"]
fn neighbours_do_not_see_each_other() {
    let world = World::new("no-share");
    let units = [("a", "b"), ("b", "a")];
    for (unit, _) in units {
        world.program(&format!("home/Box/{unit}/probe"), PROBE);
        world.write(&format!("home/Box/{unit}/file"), &format!("text of {unit}"));
    }
    world.program("home/Box/probe", PROBE);
    // The same questions with and without the limit.
    let ask = |unit: &str, other: &str| {
        let ops = [
            format!("read::/sandbox/{unit}/file"),
            format!("read::/sandbox/{other}/file"),
            format!("write::/sandbox/{other}/new"),
        ];
        let ops = ops.each_ref().map(String::as_str);
        world.probe(&format!("home/Box/{unit}/probe"), &ops)
    };
    for (unit, other) in units {
        let [own, others] = [unit, other].map(|name| format!("text of {name}"));
        assert_eq!(ask(unit, other), [own, others, "ok".into()]);
        assert!(world.exists(&format!("home/Box/{other}/new")));
    }
    for (unit, _) in units {
        world.ok(&["tag", &format!("@home/Box/{unit}"), "no-share"]);
        std::fs::remove_file(world.at(&format!("home/Box/{unit}/new"))).unwrap();
    }
    for (unit, other) in units {
        let answers = ask(unit, other);
        assert_eq!(answers[..2], [format!("text of {unit}"), "ENOENT".into()]);
        assert!(["ENOENT", "EROFS"].contains(&answers[2].as_str()));
        assert!(!world.exists(&format!("home/Box/{other}/new")));
    }

    // The root has both below it: an empty folder that cannot be written is in their place.
    for (unit, _) in units {
        let (list, write) = (
            format!("list::/sandbox/{unit}"),
            format!("write::/sandbox/{unit}/new"),
        );
        let ops = [
            &list,
            "read::/sandbox/a/file",
            &write,
            "write::/sandbox/own",
        ];
        let expected = ["", "ENOENT", "EROFS", "ok"];
        assert_eq!(world.probe("home/Box/probe", &ops), expected, "{unit}");
        assert!(!world.exists(&format!("home/Box/{unit}/new")));
    }
    world.clean();
}
