//! `--expect`: the launch starts exactly what was shown, or nothing.
use crate::sandbox::world::{Run, World};

fn shown(world: &World, file: &str) -> String {
    let run = world.ok(&["run", "--json", "--plan", file]);
    let plan = run.json("plan").expect(&run.out);
    plan["expect"].as_str().expect(&run.out).into()
}

#[track_caller]
fn changed(run: Run) {
    assert_eq!(run.code(), 125, "{}{}", run.out, run.err);
    let code = run.json("refused").expect(&run.out)["code"].clone();
    assert_eq!(code, "plan_changed", "{}", run.out);
}

/// A program of the sandbox swaps its unlisted folder `games` for a link to `target`.
fn swapped(world: &World, folder: &str, target: &str, mark: &str) {
    let file = format!("@{folder}/games/a.sh");
    world.shell(&format!("{folder}/games/a.sh"), "echo > ../mark");
    world.shell(
        &format!("{folder}/swap"),
        "mv games old; ln -s \"$1\" games",
    );
    let expect = shown(world, &file);
    world.ok(&["run", &format!("@{folder}/swap"), "--", target]);

    changed(world.run(&["run", "--json", "--expect", &expect, &file]));
    assert!(!world.exists(mark));
    // The control: without the check the other folder's program runs.
    world.ok(&["run", &file]);
    assert!(world.exists(mark));
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_link_to_another_sandbox_starts_nothing() {
    let world = World::new("expect-root");
    world.ok(&["tag", "@home/Box", "no-net"]);
    world.ok(&["init", "@home/B"]);
    world.shell("home/B/games/a.sh", "echo > ../mark");
    let target = world.at("home/B/games").display().to_string();
    swapped(&world, "home/Box", &target, "home/B/mark");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_link_to_another_unit_starts_nothing() {
    let world = World::new("expect-unit");
    world.shell("home/Box/b/games/a.sh", "echo > ../mark");
    std::fs::create_dir(world.at("home/Box/a")).unwrap();
    world.ok(&["tag", "@home/Box/a", "no-net"]);
    world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
    world.ok(&["tag", "@home/Box/b", "own"]);
    swapped(&world, "home/Box/a", "../b/games", "home/Box/b/mark");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn an_unchanged_launch_is_not_refused() {
    let world = World::new("expect-same");
    world.gate("home/Box/gate");
    let text = "[ \"$1\" = wait ] && { echo > up; read _ < gate; }; echo ran";
    world.shell("home/Box/a.sh", text);
    let file = "@home/Box/a.sh";
    let expect = shown(&world, file);
    let args = ["run", "--json", "--expect", &expect, file];
    let mut first = world.start(world.crcr(&[&args[..], &["--", "wait"]].concat()));
    first.until("the first program", || world.exists("home/Box/up"));
    assert!(world.ok(&args).joined());
    world.open_gate("home/Box/gate");
    let first = first.finish();
    assert_eq!(first.code(), 0, "{}{}", first.out, first.err);
    world.clean();

    world.shell("home/Box/a.sh", "echo new");
    assert!(world.ok(&args).err.contains("new\n"));
    world.clean();

    world.ok(&["tag", "@home/Box", "no-share"]);
    changed(world.run(&args));
    let expect = shown(&world, file);
    world.ok(&["allow", "@home/Box", "@home/Docs"]);
    changed(world.run(&["run", "--json", "--expect", &expect, file]));
    world.clean();
}
