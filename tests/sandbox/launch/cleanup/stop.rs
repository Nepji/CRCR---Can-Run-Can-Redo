//! `crcr stop`, alone and against launches.
use crate::sandbox::world::{Launch, Run, World, one_sandbox_at_most};
use std::fs;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Says that it runs in `up` and does `$1` at SIGTERM.
const STAY: &str = "trap \"$1\" TERM; echo > up; while :; do sleep 0.02; done";

#[track_caller]
fn stay(world: &World, at_term: &str) -> Launch {
    world.shell("home/Box/stay", STAY);
    let _ = fs::remove_file(world.at("home/Box/up"));
    let mut launch = world.start(world.crcr(&["run", "@home/Box/stay", "--", at_term]));
    launch.until("the program", || world.exists("home/Box/up"));
    launch
}

fn stopped(run: &Run) -> bool {
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    let done = run.out.starts_with("Stopped: ");
    assert!(
        done || run.out.starts_with("Nothing is running in "),
        "{}",
        run.out
    );
    done
}

#[test]
#[ignore = "needs a real sandbox, about 10 s"]
fn stop_asks_first_and_then_kills() {
    let world = World::new("stop");
    assert!(!stopped(&world.run(&["stop", "@home/Box"])));

    let program = stay(&world, "echo asked > asked; exit 3");
    assert!(stopped(&world.run(&["stop", "@home/Box"])));
    world.clean();
    assert_eq!(program.finish().code(), 3);
    assert_eq!(world.read("home/Box/asked"), "asked\n");
    assert!(!stopped(&world.run(&["stop", "@home/Box"])));

    // The empty text ignores the signal.
    let program = stay(&world, "");
    let begin = Instant::now();
    assert!(stopped(&world.run(&["stop", "@home/Box"])));
    let time = begin.elapsed().as_secs_f32();
    assert!((4.5..9.0).contains(&time), "{time} s");
    assert_eq!(program.finish().code(), 137);
    world.clean();

    let program = stay(&world, "");
    let begin = Instant::now();
    let run = world.ok(&["stop", "--now", "--json", "@home/Box"]);
    let time = begin.elapsed().as_secs_f32();
    assert!(time < 3.0, "{time} s");
    let result = run.json("result").expect(&run.out);
    assert_eq!(result["command"], "stop");
    assert_eq!(program.finish().code(), 137);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn all_ends_every_unit_and_a_plain_stop_one() {
    let world = World::new("all");
    fs::create_dir(world.at("home/Box/a")).unwrap();
    world.ok(&["tag", "@home/Box/a", "no-share"]);
    let units = |world: &World| {
        world.shell("home/Box/a/stay", STAY);
        let _ = fs::remove_file(world.at("home/Box/a/up"));
        let mut a = world.start(world.crcr(&["run", "@home/Box/a/stay", "--", "exit 4"]));
        a.until("the program of a", || world.exists("home/Box/a/up"));
        (a, stay(world, "exit 3"))
    };
    let (mut a, root) = units(&world);
    assert!(stopped(&world.run(&["stop", "@home/Box"])));
    assert_eq!(root.finish().code(), 3);
    assert!(!a.ended());
    assert!(stopped(&world.run(&["stop", "@home/Box/a"])));
    assert_eq!(a.finish().code(), 4);
    world.clean();

    let (a, root) = units(&world);
    assert!(stopped(&world.run(&["stop", "--all", "@home/Box"])));
    world.clean();
    assert_eq!((a.finish().code(), root.finish().code()), (4, 3));
}

#[test]
#[ignore = "needs a real sandbox, about 10 s"]
fn stop_during_a_start_misses_no_program() {
    let world = World::new("during");
    world.shell("home/Box/stay", STAY);
    let mut early = 0;
    for round in 0..30 {
        let _ = fs::remove_file(world.at("home/Box/up"));
        let mut launch = world.start(world.crcr(&["run", "@home/Box/stay", "--", ""]));
        // From before the lock is taken until the program runs.
        sleep(Duration::from_millis(round * 5));
        let ran = world.exists("home/Box/up");
        early += usize::from(!ran);
        if !stopped(&world.run(&["stop", "--now", "@home/Box"])) {
            assert!(!ran, "{round}: a running program was not found");
            launch.until("the program", || world.exists("home/Box/up"));
            assert!(stopped(&world.run(&["stop", "--now", "@home/Box"])));
        }
        world.clean();
        let code = launch.finish().code();
        assert!([125, 137].contains(&code), "{round}: {code}");
    }
    assert!(early > 0, "no stop came during a start");
}

#[test]
#[ignore = "needs a real sandbox"]
fn two_stops_at_once() {
    let world = World::new("twice");
    for round in 0..10 {
        let program = stay(&world, "sleep 0.2; exit 3");
        let both = [(); 2].map(|()| world.start(world.crcr(&["stop", "@home/Box"])));
        let both = both.map(|stop| stopped(&stop.finish()));
        assert!(both.contains(&true), "{round}");
        world.clean();
        assert_eq!(program.finish().code(), 3, "{round}");
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn launch_during_a_stop_is_refused_or_new() {
    let world = World::new("meanwhile");
    world.shell("home/Box/next", "cat state; echo > ran");
    for round in 0..10 {
        for file in ["state", "ran"] {
            let _ = fs::remove_file(world.at("home/Box").join(file));
        }
        let old = stay(
            &world,
            "echo ending > state; sleep 0.3; echo ended > state; exit 3",
        );
        let mut stop = world.start(world.crcr(&["stop", "@home/Box"]));
        stop.until("the end of the program", || world.exists("home/Box/state"));
        sleep(Duration::from_millis(round * 40));
        let next = world.start(world.crcr(&["run", "@home/Box/next"]));
        let next = next.finish_while(one_sandbox_at_most);
        if next.code() == 0 {
            assert_eq!(
                next.out, "ended\n",
                "{round}: it joined a sandbox that ends"
            );
        } else {
            assert_eq!(next.code(), 125, "{round}: {}", next.err);
            assert!(!world.exists("home/Box/ran"), "{round}");
        }
        assert!(stopped(&stop.finish()));
        assert_eq!(old.finish().code(), 3, "{round}");
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn launch_right_after_a_stop_works() {
    let world = World::new("after");
    world.shell("home/Box/next", "echo ran >&2");
    for round in 0..20 {
        let old = stay(&world, "exit 3");
        assert!(stopped(&world.run(&["stop", "@home/Box"])));
        let next = world.run(&["run", "--json", "@home/Box/next"]);
        assert_eq!(next.code(), 0, "{round}: {}{}", next.out, next.err);
        assert!(!next.joined() && next.err.contains("ran\n"), "{round}");
        assert_eq!(old.finish().code(), 3, "{round}");
    }
    world.clean();
}

/// A start that hangs between `fork` and `exec` could be any program: the whole sandbox ends after 10 s.
#[test]
#[ignore = "needs a real sandbox, about 15 s"]
fn program_that_stops_new_processes_ends_the_sandbox() {
    let world = World::new("hang");
    let host = std::fs::read_link("/proc/self/ns/pid").unwrap();
    let text = "#!/usr/bin/python3
import os, signal, sys
# On the host, or with the host's processes in reach, this would stop every process of the user.
if not os.path.isfile('/run/crcr') or os.readlink('/proc/self/ns/pid') == 'HOST':
    sys.exit('not in a sandbox')
open('up', 'w').close()
while True:
    try:
        os.kill(-1, signal.SIGSTOP)
    except ProcessLookupError:
        pass
";
    let text = text.replace("HOST", host.to_str().unwrap());
    world.program("home/Box/hostile", &text);
    world.shell("home/Box/next", "echo > ran-$1");
    let mut hostile = world.start(world.crcr(&["run", "@home/Box/hostile"]));
    hostile.until("the hostile program", || world.exists("home/Box/up"));
    for round in 0..50 {
        let mut command = world.crcr(&["run", "--json", "@home/Box/next", "--"]);
        command.arg(round.to_string());
        let mut next = world.start(command);
        let begin = Instant::now();
        while !next.ended() && !next.out().contains("\"started\"") {
            assert!(begin.elapsed() < Duration::from_secs(30), "no answer");
            sleep(Duration::from_millis(5));
        }
        if next.out().contains("\"started\"") {
            // Stopped a moment too late, as a program: try again.
            continue;
        }
        let time = begin.elapsed().as_secs_f32();
        assert!(time > 5.0, "not the case that is tested, {time} s");
        let next = next.finish();
        assert_eq!(next.code(), 125, "{}{}", next.out, next.err);
        assert!(!world.exists(&format!("home/Box/ran-{round}")));
        let hostile = hostile.finish();
        assert_eq!(hostile.code(), 125, "{}", hostile.err);
        world.clean();
        return;
    }
    panic!("no start was stopped before its program ran");
}
