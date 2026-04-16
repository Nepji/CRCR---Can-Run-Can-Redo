//! SIGKILL to each process of a launch. A program that still runs is seen by what it writes.
use crate::sandbox::world::{Launch, World, kill, until};
use rustix::process::Signal;
use std::fs;
use std::thread::sleep;
use std::time::Duration;

/// Four processes that write their number without a pause.
const WRITER: &str = "for i in 1 2 3 4; do while :; do echo $1; done >> log & done; wait";

fn size(world: &World) -> u64 {
    world
        .at("home/Box/log")
        .metadata()
        .map_or(0, |log| log.len())
}

#[track_caller]
fn writer(world: &World, number: usize) -> Launch {
    let number = number.to_string();
    let mut command = world.crcr(&["run", "@home/Box/writer", "--"]);
    command.arg(&number);
    let mut launch = world.start(command);
    // Its own: the one before may still write.
    launch.until("a line of the writer", || {
        world
            .read("home/Box/log")
            .lines()
            .any(|line| line == number)
    });
    launch
}

#[test]
#[ignore = "needs a real sandbox"]
fn killed_keeper_or_bwrap_leaves_nothing() {
    let world = World::new("killed");
    world.shell("home/Box/writer", WRITER);
    for victim in [World::keeper, World::bwrap] {
        let first = writer(&world, 1);
        let mut join = world.start(world.crcr(&["run", "@home/Box/writer", "--", "2"]));
        join.until("the second writer", || {
            world.read("home/Box/log").contains('2')
        });
        kill(victim(&world), Signal::KILL);
        for launch in [first, join] {
            let run = launch.finish();
            assert_eq!(run.code(), 125, "{}", run.err);
            assert!(run.err.starts_with("crcr: "), "{}", run.err);
        }
        world.gone(10);
        let before = size(&world);
        sleep(Duration::from_millis(100));
        assert_eq!(size(&world), before);

        world.shell("home/Box/ok", "echo ran");
        assert_eq!(world.ok(&["run", "@home/Box/ok"]).out, "ran\n");
        world.clean();
        fs::remove_file(world.at("home/Box/log")).unwrap();
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn killed_client_leaves_its_program_running() {
    let world = World::new("client");
    world.shell("home/Box/writer", WRITER);
    let first = writer(&world, 1);
    kill(first.pid(), Signal::KILL);
    drop(first);
    let before = size(&world);
    until(5, "more lines", || size(&world) > before + 1000);
    world.shell("home/Box/ok", "echo ran");
    assert!(world.ok(&["run", "--json", "@home/Box/ok"]).joined());
    let before = size(&world);
    until(5, "more lines", || size(&world) > before + 1000);

    world.ok(&["stop", "--now", "@home/Box"]);
    let before = size(&world);
    world.clean();
    assert_eq!(size(&world), before);
}

/// Two sandboxes at once would mix their numbers.
#[test]
#[ignore = "needs a real sandbox, about 15 s"]
fn launch_right_after_a_killed_keeper_is_alone() {
    let world = World::new("alone");
    world.shell("home/Box/writer", WRITER);
    let mut old = writer(&world, 0);
    for round in 1..=50 {
        kill(world.keeper(), Signal::KILL);
        let new = writer(&world, round);
        assert_eq!(old.finish().code(), 125, "{round}");
        old = new;
    }
    world.ok(&["stop", "--now", "@home/Box"]);
    drop(old);
    world.clean();
    let log = world.read("home/Box/log");
    let mut seen: Vec<usize> = log.lines().map(|line| line.parse().unwrap()).collect();
    assert!(seen.is_sorted(), "two sandboxes wrote at once");
    seen.dedup();
    assert_eq!(seen, Vec::from_iter(0..=50));
}

/// The faster half: `allow` needs no new sandbox, so it comes first while the old one still ends.
#[test]
#[ignore = "needs a real sandbox, about 20 s"]
fn allow_right_after_a_killed_keeper_waits_or_refuses() {
    let world = World::new("allow");
    world.shell("home/Box/writer", WRITER);
    fs::create_dir(world.at("home/Box/flagged")).unwrap();
    let mut done = 0;
    for round in 0..50 {
        let old = writer(&world, round);
        kill(world.keeper(), Signal::KILL);
        let allow = world.run(&["allow", "--json", "@home/Box/flagged", "@home/Docs"]);
        let before = size(&world);
        if allow.code() == 0 {
            done += 1;
            // No condition to wait for: nothing may happen.
            sleep(Duration::from_millis(20));
            assert_eq!(size(&world), before, "{round}: a program still runs");
        } else {
            let refused = allow.json("refused").expect(&allow.out);
            let known = ["running", "list_running", "busy"];
            assert!(
                known.contains(&refused["code"].as_str().unwrap()),
                "{refused}"
            );
        }
        assert_eq!(old.finish().code(), 125, "{round}");
        world.gone(10);
        if allow.code() == 0 {
            world.ok(&["untag", "@home/Box/flagged"]);
        }
    }
    println!("{done} of 50 waited");
    assert!(done > 0, "`allow` was refused each time");
}

#[test]
#[ignore = "needs a real sandbox, about 20 s"]
fn stop_right_after_a_killed_keeper_waits_or_refuses() {
    let world = World::new("left");
    world.shell("home/Box/writer", WRITER);
    let mut done = 0;
    for round in 0..50 {
        let old = writer(&world, round);
        kill(world.keeper(), Signal::KILL);
        let stop = world.run(&["stop", "--json", "@home/Box"]);
        let before = size(&world);
        if stop.code() == 0 {
            done += 1;
            // No condition to wait for: nothing may happen.
            sleep(Duration::from_millis(20));
            assert_eq!(size(&world), before, "{round}: a program still runs");
        } else {
            let refused = stop.json("refused").expect(&stop.out);
            assert_eq!(refused["code"], "busy", "{round}: {refused}");
        }
        assert_eq!(old.finish().code(), 125, "{round}");
        world.gone(10);
    }
    println!("{done} of 50 waited");
    assert!(done > 0, "`stop` was refused each time");
    world.ok(&["stop", "@home/Box"]);
}
