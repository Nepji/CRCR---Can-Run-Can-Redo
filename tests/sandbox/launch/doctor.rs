//! The report of `crcr doctor`, with an invisible compositor and without a display.
use crate::sandbox::world::{Compositor, World};
use serde_json::Value;
use std::fs;
use std::process::Command;

/// The one line of `--json`, and its checks by name, in order.
fn report(world: &World, mut command: Command) -> (Value, Vec<(String, Value)>) {
    command.arg("--json");
    let run = world.start(command).finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert_eq!(run.out.lines().count(), 1, "{}", run.out);
    let line: Value = serde_json::from_str(&run.out).unwrap();
    let checks = line["data"]["checks"].as_array().unwrap();
    let checks = checks
        .iter()
        .map(|check| (check["name"].as_str().unwrap().into(), check.clone()));
    let checks = checks.collect();
    (line, checks)
}

fn names(checks: &[(String, Value)]) -> Vec<&str> {
    checks.iter().map(|(name, _)| name.as_str()).collect()
}

fn of<'a>(checks: &'a [(String, Value)], name: &str) -> &'a Value {
    &checks.iter().find(|(found, _)| found == name).unwrap().1
}

/// The folder of the security context must not stay.
fn nothing_left(world: &World) {
    let all = fs::read_dir(world.at("run")).unwrap().flatten();
    let left: Vec<_> = all
        .filter(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"crcr-doctor-")
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

const ORDER: [&str; 22] = [
    "copy",
    "cpu",
    "flatpak",
    "runtime",
    "kernel",
    "shell",
    "namespaces",
    "bwrap",
    "once",
    "network",
    "names",
    "sound",
    "wayland",
    "context",
    "clipboard",
    "xwayland",
    "wine",
    "proton",
    "gpu",
    "cve",
    "previews",
    "handler",
];

#[test]
#[ignore = "needs a real sandbox and kwin_wayland"]
fn every_line_with_a_display() {
    let world = World::new("doctor-report");
    let compositor = Compositor::new(&world);
    let mut command = world.crcr(&["doctor"]);
    command.env("WAYLAND_DISPLAY", &compositor.socket);
    let (line, checks) = report(&world, command);

    assert_eq!(names(&checks), [&ORDER[..], &["escape"]].concat());
    let system = line["data"]["system"]["code"].as_str().unwrap();
    assert!(system.starts_with("system_"), "{line}");
    for name in ["namespaces", "bwrap", "wayland", "context", "escape"] {
        assert_eq!(of(&checks, name)["state"], "ok", "{line}");
    }
    // KWin offers both, behind a context too.
    let clipboard = of(&checks, "clipboard");
    assert_eq!(clipboard["state"], "warning", "{line}");
    let said = clipboard["text"].as_str().unwrap();
    assert!(
        said.contains("what you copy") && said.contains("draw over the desktop"),
        "{said}"
    );
    // The sandbox that `World` made is known.
    let fix = of(&checks, "previews")["fix"].as_str().unwrap();
    assert!(
        fix.contains(world.at("home/Box").to_str().unwrap()),
        "{fix}"
    );
    world.gone(10);
    nothing_left(&world);
}

#[test]
#[ignore = "needs a real sandbox"]
fn without_a_display_and_with_a_folder() {
    let world = World::new("doctor-plain");
    let (_, checks) = report(&world, world.crcr(&["doctor", "@home/Box"]));
    let shown: Vec<_> = ORDER
        .into_iter()
        .filter(|name| !["context", "clipboard"].contains(name))
        .chain(["escape"])
        .collect();
    assert_eq!(names(&checks), shown);
    assert_eq!(of(&checks, "wayland")["state"], "warning");
    assert_eq!(of(&checks, "previews")["state"], "warning");
    // Never switched on in this home.
    assert_eq!(of(&checks, "handler")["state"], "ok");

    let run = world.run(&["doctor"]);
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(
        run.out.contains("\nLaunches work on this system.\n"),
        "{}",
        run.out
    );
    world.gone(10);
    nothing_left(&world);
}

#[test]
#[ignore = "needs a real sandbox"]
fn it_refuses_before_it_tests() {
    let world = World::new("doctor-refused");
    let outside = world.run(&["doctor", "--json", "@home/Docs"]);
    outside.refused(3, "not_in_sandbox");
    world.write("config/crcr/access.toml", "nonsense");
    let broken = world.run(&["doctor", "--json"]);
    broken.refused(3, "access_invalid");
}
