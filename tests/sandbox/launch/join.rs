//! Programs that share one sandbox, and what a launcher learns of its program.
use crate::sandbox::world::{World, kill, one_sandbox_at_most, until};
use rustix::process::Signal;
use std::collections::BTreeSet;
use std::fs;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs a real sandbox"]
fn exit_codes() {
    let world = World::new("codes");
    world.shell("home/Box/end", "echo ran; eval \"$1\"");
    for (end, code, signal) in [
        ("exit 0", 0, None),
        ("exit 7", 7, None),
        ("kill -9 $$", 137, Some(9)),
        ("kill -15 $$", 143, Some(15)),
    ] {
        let run = world.run(&["run", "@home/Box/end", "--", end]);
        assert_eq!((run.code(), run.out.as_str()), (code, "ran\n"), "{end}");

        let run = world.run(&["run", "--json", "@home/Box/end", "--", end]);
        assert_eq!(run.code(), code, "{end}: {}{}", run.out, run.err);
        assert!(run.err.contains("ran\n"), "{}", run.err);
        let exited = run.json("exited").expect(&run.out);
        assert_eq!(exited["signal"].as_i64(), signal, "{exited}");
        let own = signal.is_none().then_some(i64::from(code));
        assert_eq!(exited["code"].as_i64(), own, "{exited}");
    }
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn second_program_shares_the_first_ones_sandbox() {
    let world = World::new("shared");
    world.gate("home/Box/gate");
    world.shell(
        "home/Box/first",
        "echo private > /tmp/note; echo > up; read _ < gate",
    );
    world.shell("home/Box/second", "cat /tmp/note 2>&1; echo ran");
    let mut first = world.start(world.crcr(&["run", "--json", "@home/Box/first"]));
    first.until("the first program", || world.exists("home/Box/up"));

    let second = world.ok(&["run", "@home/Box/second"]);
    assert_eq!(second.out, "private\nran\n");
    assert!(world.ok(&["run", "--json", "@home/Box/second"]).joined());

    world.open_gate("home/Box/gate");
    let first = first.finish();
    assert_eq!(first.code(), 0, "{}", first.err);
    assert!(!first.joined());
    world.clean();

    let third = world.ok(&["run", "@home/Box/second"]);
    assert!(!third.out.contains("private") && third.out.ends_with("ran\n"));
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn other_limits_do_not_join() {
    let world = World::new("differs");
    world.shell("home/Box/second", "echo > ran");
    // Listed before: a folder cannot be listed while programs run.
    world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
    world.ok(&["tag", "@home/Box", "own"]);
    let first = world.hold();
    world.ok(&["run", "@home/Box/second"]);
    fs::remove_file(world.at("home/Box/ran")).unwrap();

    world.ok(&["tag", "@home/Box", "no-net"]);
    let second = world.run(&["run", "--json", "@home/Box/second"]);
    second.refused(125, "differs");
    assert!(!world.exists("home/Box/ran"));

    world.open_gate("home/Box/gate");
    assert_eq!(first.finish().code(), 0);
    world.clean();
    world.ok(&["run", "@home/Box/second"]);
    assert!(world.exists("home/Box/ran"));
}

#[test]
#[ignore = "needs a real sandbox"]
fn twenty_launches_at_once_give_one_sandbox() {
    let world = World::new("twenty");
    fs::create_dir(world.at("home/Box/here")).unwrap();
    // Nobody ends before all are there, so the numbers of their namespaces can be compared.
    world.shell(
        "home/Box/all",
        "echo > here/$1; while [ $(ls here | wc -l) -lt 20 ]; do sleep 0.01; done; readlink /proc/self/ns/pid >&2",
    );
    let start = |n: usize| {
        let mut command = world.crcr(&["run", "--json", "@home/Box/all", "--"]);
        world.start({
            command.arg(n.to_string());
            command
        })
    };
    let all: Vec<_> = (0..20).map(start).collect();
    let (mut spaces, mut first) = (BTreeSet::new(), 0);
    for launch in all {
        let run = launch.finish_while(one_sandbox_at_most);
        assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
        first += usize::from(!run.joined());
        spaces.insert(run.err);
    }
    assert_eq!((spaces.len(), first), (1, 1), "{spaces:?}");
    assert!(spaces.first().unwrap().starts_with("pid:["));
    world.clean();
}

/// The second launch starts from 10 ms before to 30 ms after the end of the only program.
#[test]
#[ignore = "needs a real sandbox, about 30 s"]
fn no_launch_is_lost_when_the_keeper_ends() {
    let world = World::new("ending");
    world.shell("home/Box/next", "echo $1 >> log");
    let (mut joined, mut log) = (0, String::new());
    for round in 0..100_i32 {
        let first = world.hold();
        let (mut next, mut open) = (None, false);
        let begin = Instant::now();
        let after = Duration::from_millis(10);
        // 0.8 ms further each time, in two sweeps of 50 rounds.
        let start = Duration::from_micros((round as u64 % 50) * 800);
        while next.is_none() || !open {
            if !open && begin.elapsed() >= after {
                world.open_gate("home/Box/gate");
                open = true;
            }
            if next.is_none() && begin.elapsed() >= start {
                let mut command = world.crcr(&["run", "--json", "@home/Box/next", "--"]);
                command.arg(round.to_string());
                next = Some(world.start(command));
            }
            sleep(Duration::from_micros(100));
        }
        let next = next.unwrap().finish_while(one_sandbox_at_most);
        assert_eq!(next.code(), 0, "{round}: {}{}", next.out, next.err);
        joined += usize::from(next.joined());
        assert_eq!(first.finish().code(), 0, "{round}");
        log += &format!("{round}\n");
        assert_eq!(world.read("home/Box/log"), log);
    }
    world.clean();
    println!("{joined} of 100 joined");
    assert!((1..100).contains(&joined), "{joined} of 100 joined");
}

/// The keeper serves several launchers: the end of one is not the end of the others.
#[test]
#[ignore = "needs a real sandbox"]
fn signal_reaches_only_its_own_program() {
    let world = World::new("own");
    let first = world.hold();
    world.shell(
        "home/Box/other",
        "trap 'exit 9' TERM; echo > other-up; while :; do sleep 0.05; done",
    );
    let mut other = world.start(world.crcr(&["run", "@home/Box/other"]));
    other.until("the other program", || world.exists("home/Box/other-up"));
    kill(other.pid(), Signal::TERM);
    assert_eq!(other.finish().code(), 9);
    world.open_gate("home/Box/gate");
    assert_eq!(first.finish().code(), 0);
    until(10, "the end", || world.sockets().is_empty());
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox, about 5 s"]
fn running_programs_are_named() {
    use rustix::process::{Pid, Signal, kill_process};
    let world = World::new("names");
    std::fs::create_dir(world.at("home/Box/a")).unwrap();
    let running = || {
        let status = world.ok(&["status", "--json", "@home/Box"]);
        status.json("result").unwrap()["data"]["roots"][0]["units"][0]["running"].clone()
    };
    assert_eq!(running(), serde_json::json!([]));
    let holder = world.hold();
    assert_eq!(running(), serde_json::json!(["hold"]));
    let tag = ["tag", "--json", "@home/Box/a", "no-net"];
    let refused = world.run(&tag).refused(3, "list_running");
    assert_eq!(refused["args"]["programs"], "hold");

    let keeper = Pid::from_raw(world.keeper()).unwrap();
    kill_process(keeper, Signal::STOP).unwrap();
    let silent = running();
    let run = world.run(&tag);
    kill_process(keeper, Signal::CONT).unwrap();
    assert_eq!(silent, serde_json::Value::Null);
    run.refused(3, "busy");

    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
    assert_eq!(running(), serde_json::json!([]));
}
