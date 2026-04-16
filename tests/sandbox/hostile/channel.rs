//! The ways from a program to process 1, to the keeper and to what its launcher holds.
use crate::sandbox::terminal::Terminal;
use crate::sandbox::world::{PROBE, World, until};
use std::fs::{self, File};
use std::process::Command;

#[test]
#[ignore = "needs a real sandbox"]
fn process_1_and_keeper_are_out_of_reach() {
    let world = World::new("channel");
    world.program("home/Box/probe", PROBE);
    let holder = world.hold();
    let named = |name: &str| world.sockets().iter().any(|path| path.ends_with(name));
    assert!(named("keeper.sock"), "{:?}", world.sockets());
    world.write("home/Box/own.sock", "");
    // `trace` on the host: a process may trace its own child.
    assert_eq!(world.on_host(&["trace"]), ["ok"]);
    let ops = [
        "find::keeper.sock",
        "find::stage.sock",
        "find::own.sock",
        "list::/proc/1/fd",
        "trace1",
        "limits1",
        "signals1",
    ];
    let expected = [
        "none",
        "none",
        "/sandbox/own.sock",
        "EACCES",
        "EPERM",
        "EPERM",
        "alive",
    ];
    assert_eq!(world.probe("home/Box/probe", &ops), expected);
    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
}

/// With a folder as a descriptor a program could leave the sandbox through `..`.
#[test]
#[ignore = "needs a real sandbox"]
fn folder_as_descriptor_is_refused() {
    let world = World::new("folder");
    world.program("home/Box/probe", PROBE);
    world.shell("home/Box/p", "echo > ran");
    world.write("home/Docs/file", "outside");
    fs::create_dir(world.at("home/Docs/in")).unwrap();
    let on = |fd: i32, command: &Command| {
        let line = format!("folder=$1; shift; exec \"$@\" {fd}< \"$folder\"");
        let mut shell = world.command("/bin/sh", &["-c", &line, "sh", "@home/Docs/in"]);
        shell.arg(command.get_program()).args(command.get_args());
        shell
    };
    let mut host = world.command("/usr/bin/cat", &[]);
    host.arg("/proc/self/fd/0/../file");
    assert_eq!(world.start(on(0, &host)).finish().out, "outside");

    let run = world.crcr(&["run", "--json", "@home/Box/p"]);
    // With `--json` the program does not get the output of `crcr`.
    let plain = world.crcr(&["run", "@home/Box/p"]);
    for joined in [false, true] {
        let holder = joined.then(|| world.hold());
        // With `--json` descriptor 2 is refused in the place of 1.
        for (fd, json) in [(0, true), (1, false), (2, true), (2, false)] {
            let run = if json { &run } else { &plain };
            let refused = world.start(on(fd, run)).finish();
            // Its own output goes nowhere if that is the folder.
            if json {
                refused.refused(125, "io_failed");
            } else {
                assert_eq!(refused.code(), 125, "descriptor {fd}");
            }
            if fd == 1 {
                assert!(refused.err.contains("/dev/fd/1"), "{}", refused.err);
            }
            assert!(!world.exists("home/Box/ran"), "descriptor {fd}");
        }
        if let Some(holder) = holder {
            world.open_gate("home/Box/gate");
            assert_eq!(holder.finish().code(), 0);
        }
    }
    world.clean();
    world.ok(&["run", "@home/Box/p"]);
    assert!(world.exists("home/Box/ran"));
}

#[test]
#[ignore = "needs a real sandbox"]
fn file_as_input_is_not_changed() {
    let world = World::new("file");
    world.program("home/Box/probe", PROBE);
    world.shell("home/Box/cat", "cat");
    let ops = ["write::/proc/self/fd/0"];
    let from = |mut command: Command| {
        let input = world.write("home/Docs/input", "input\n");
        command.stdin(File::open(input).unwrap());
        command
    };
    let mut host = world.command("/usr/bin/python3", &["-c", PROBE]);
    host.args(ops);
    assert_eq!(world.answers(from(host), &ops), ["ok"]);
    assert_eq!(world.read("home/Docs/input"), "input\nwritten\n");

    for joined in [false, true] {
        let holder = joined.then(|| world.hold());
        let mut run = world.crcr(&["run", "@home/Box/probe", "--"]);
        run.args(ops);
        // Its answer does not matter: a pipe takes the text.
        world.answers(from(run), &ops);
        assert_eq!(world.read("home/Docs/input"), "input\n");
        let cat = world.start(from(world.crcr(&["run", "@home/Box/cat"])));
        assert_eq!(cat.finish().out, "input\n");
        if let Some(holder) = holder {
            world.open_gate("home/Box/gate");
            assert_eq!(holder.finish().code(), 0);
        }
    }
    world.clean();
}

/// Its launcher ends and leaves a child behind that still holds the terminal.
#[test]
#[ignore = "needs a real sandbox"]
fn program_left_behind_reads_no_password() {
    let world = World::new("password");
    let text = "#!/usr/bin/python3
import os, select, signal, time
if os.fork():
    while not os.path.exists('leave'):
        time.sleep(0.01)
    os._exit(0)
signal.signal(signal.SIGHUP, signal.SIG_IGN)
typed, beats, reading = open('typed', 'ab', 0), open('beats', 'ab', 0), True
for _ in range(1500):
    if os.path.exists('over'):
        break
    if reading and select.select([0], [], [], 0)[0]:
        try:
            data = os.read(0, 1000)
        except OSError:
            data = b''
        typed.write(data)
        reading = bool(data)
    beats.write(b'.')
    time.sleep(0.02)
";
    let test = |folder: &str, command: &Command| {
        let at = |name: &str| format!("{folder}/{name}");
        let terminal = Terminal::with(&world, "plain", command);
        terminal.until("the program", |_| !world.read(&at("beats")).is_empty());
        terminal.write(b"early\r");
        terminal.until("the first line", |_| {
            world.read(&at("typed")).contains("early")
        });
        world.write(&at("leave"), "");
        terminal.until_event("code 0");
        terminal.write(b"password\r");
        let beats = || world.read(&at("beats")).len();
        let (before, wait) = (beats(), 25);
        until(10, "the program that is left", || beats() > before + wait);
        let typed = world.read(&at("typed"));
        world.write(&at("over"), "");
        typed.contains("password")
    };
    // On the host it reads it. Both have the terminal's own process group, so no rule of job control stops them.
    let host = world.program("home/Docs/p", text);
    let mut here = Command::new("/bin/sh");
    here.args(["-c", "cd \"${1%/*}\"; exec \"$1\"", "sh"])
        .arg(host);
    assert!(test("home/Docs", &here), "the control does not read it");
    world.program("home/Box/p", text);
    let inside = test("home/Box", &world.crcr(&["run", "@home/Box/p"]));
    assert!(!inside, "a program read the password");
    world.clean();
}
