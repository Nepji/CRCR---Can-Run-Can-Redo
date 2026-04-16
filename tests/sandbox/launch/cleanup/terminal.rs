//! The user's terminal, with real signals to a real client.
use crate::sandbox::terminal::Terminal;
use crate::sandbox::world::{World, kill, until};
use rustix::process::Signal;
use std::fs;

/// Says `up` and does the first argument at a signal.
const ON_SIGNAL: &str = "trap \"$1\" INT WINCH; echo up; while :; do sleep 0.02; done";

#[test]
#[ignore = "needs a real sandbox"]
fn control_c_reaches_the_program() {
    let world = World::new("ctrl-c");
    world.shell("home/Box/p", ON_SIGNAL);
    let args = ["run", "@home/Box/p", "--", "echo caught; exit 5"];
    // Started with `&` it inherits that SIGINT is ignored, which must not reach the program.
    for mode in ["job", "background"] {
        let terminal = Terminal::with(&world, mode, &world.crcr(&args));
        let before = terminal.settings();
        terminal.until_seen("up");
        if mode == "job" {
            terminal.until_raw();
        } else {
            assert_eq!(terminal.settings(), before);
        }
        terminal.write(b"\x03");
        terminal.until_event("code 5");
        terminal.until_seen("caught");
        assert_eq!(terminal.settings(), before, "{mode}");
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn control_z_gives_the_terminal_back() {
    let world = World::new("ctrl-z");
    world.shell(
        "home/Box/p",
        "echo up; read line; echo \"got $line\"; exit 6",
    );
    let terminal = Terminal::new(&world, &world.crcr(&["run", "@home/Box/p"]));
    let before = terminal.settings();
    terminal.until_seen("up");
    terminal.until_raw();
    let raw = terminal.settings();
    assert_ne!(raw, before);
    terminal.write(b"\x1a");
    terminal.until_event("stopped");
    assert_eq!(terminal.settings(), before);

    terminal.go_on();
    until(10, "raw settings again", || terminal.settings() == raw);
    terminal.write(b"hello\r");
    terminal.until_seen("got hello");
    terminal.until_event("code 6");
    assert_eq!(terminal.settings(), before);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn new_size_reaches_the_program() {
    let world = World::new("size");
    world.shell("home/Box/p", ON_SIGNAL);
    let args = ["run", "@home/Box/p", "--", "stty size; exit 4"];
    let terminal = Terminal::new(&world, &world.crcr(&args));
    terminal.until_seen("up");
    terminal.until_raw();
    terminal.resize(50, 132);
    terminal.until_seen("50 132");
    terminal.until_event("code 4");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn signal_to_the_client_restores_the_terminal() {
    let world = World::new("signals");
    world.shell("home/Box/p", ON_SIGNAL);
    for (signal, event) in [(Signal::TERM, "code 143"), (Signal::HUP, "code 129")] {
        let command = world.crcr(&["run", "@home/Box/p", "--", ":"]);
        let terminal = Terminal::new(&world, &command);
        let before = terminal.settings();
        terminal.until_seen("up");
        terminal.until_raw();
        assert_ne!(terminal.settings(), before);
        kill(terminal.client(), signal);
        terminal.until_event(event);
        assert_eq!(terminal.settings(), before, "{event}");
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox, about 6 s"]
fn program_writes_on_after_its_client_was_killed() {
    let world = World::new("orphan");
    let text = "#!/usr/bin/python3
import os, time
print('up', flush=True)
while not os.path.exists('go'):
    time.sleep(0.01)
said = 'ok'
try:
    for _ in range(64):
        data = b'x' * 16384
        while data:
            data = data[os.write(1, data):]
        time.sleep(2 / 64)
except OSError as error:
    said = str(error)
open('said-new', 'w').write(said)
os.rename('said-new', 'said')
";
    world.program("home/Box/p", text);
    // Ctrl+S stops all output of the program's terminal.
    for typed in [b"".as_slice(), b"\x13"] {
        let terminal = Terminal::new(&world, &world.crcr(&["run", "@home/Box/p"]));
        terminal.until_seen("up");
        terminal.until_raw();
        terminal.write(typed);
        if !typed.is_empty() {
            // Nothing shows that it has arrived.
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        kill(terminal.client(), Signal::KILL);
        terminal.until_event("code -9");
        fs::write(world.at("home/Box/go"), "").unwrap();
        until(20, "the end of 1 MiB", || world.exists("home/Box/said"));
        assert_eq!(world.read("home/Box/said"), "ok", "{typed:?}");
        world.clean();
        for file in ["go", "said"] {
            fs::remove_file(world.at("home/Box").join(file)).unwrap();
        }
    }
}

#[test]
#[ignore = "needs a real sandbox, about 20 s"]
fn output_at_the_end_is_complete() {
    let world = World::new("output");
    world.shell(
        "home/Box/p",
        "head -c 20480 /dev/zero | tr '\\0' '#'; echo END",
    );
    let mut holder = None;
    for round in 0..100 {
        // First 50 sandboxes of their own, then 50 joins.
        if round == 50 {
            holder = Some(world.hold());
        }
        let terminal = Terminal::new(&world, &world.crcr(&["run", "@home/Box/p"]));
        terminal.until_event("code 0");
        terminal.until_seen("END");
        let count = terminal.seen().matches('#').count();
        assert_eq!(count, 20480, "{round}");
    }
    world.open_gate("home/Box/gate");
    assert_eq!(holder.unwrap().finish().code(), 0);
    world.clean();
}
