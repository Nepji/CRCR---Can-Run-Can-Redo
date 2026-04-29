//! Windows on an invisible compositor, and starts without one.
use crate::sandbox::world::{Compositor, World, below, kill, reach, until};
use rustix::process::Signal;
use std::fs;
use std::path::Path;
use std::process::Command;

const CLIENT: &str = include_str!("../probes/wayland.py");
const MANAGER: &str = "wp_security_context_manager_v1";

fn crcr(world: &World, display: &Path, args: &[&str]) -> Command {
    let mut command = world.crcr(args);
    command.env("WAYLAND_DISPLAY", display);
    command
}

/// The pipes of which a process has this end: '0' for reading, '1' for writing.
fn pipes(pid: i32, end: char) -> Vec<String> {
    let files = fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten();
    let files = files.filter(|file| {
        let name = file.file_name().into_string().unwrap();
        let info = fs::read_to_string(format!("/proc/{pid}/fdinfo/{name}")).unwrap_or_default();
        let flags = info.lines().find_map(|line| line.strip_prefix("flags:"));
        flags.is_some_and(|flags| flags.trim().ends_with(end))
    });
    let targets = files.filter_map(|file| fs::read_link(file.path()).ok());
    let names = targets.map(|target| target.display().to_string());
    names.filter(|name| name.starts_with("pipe:")).collect()
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_window_behind_a_context() {
    let world = World::new("window");
    let client = world.program("home/Box/client", CLIENT);
    let compositor = Compositor::new(&world);
    let display = &compositor.socket;

    // The compositor does offer contexts, and the client works.
    let mut host = world.command(client, &[]);
    host.arg(display);
    let host = world.answers(host, &["globals", "window"]);
    assert!(host[0].split(' ').any(|name| name == MANAGER), "{host:?}");
    assert_eq!(host[1], "window");

    world.gate("home/Box/gate");
    world.shell(
        "home/Box/hold",
        "ls -A $XDG_RUNTIME_DIR > up; read _ < gate",
    );
    let mut holder = world.start(crcr(&world, display, &["run", "@home/Box/hold"]));
    let up = "home/Box/up";
    holder.until("the first program", || !world.read(up).is_empty());
    assert_eq!(world.read(up), "wayland-0\n");

    // It joins: the display is the one of the running sandbox, not that of the caller.
    let inside = world.crcr(&["run", "@home/Box/client"]);
    let inside = world.answers(inside, &["globals", "window"]);
    assert_eq!(inside[1], "window");
    for name in inside[0].split(' ') {
        // Seen on the host's own socket above, so its absence shows that this is another one.
        assert_ne!(name, MANAGER);
        let bad = [
            "fake_input",
            "screencast",
            "screencopy",
            "plasma_window",
            "virtual_keyboard",
        ];
        assert!(!bad.iter().any(|bad| name.contains(bad)), "{name}");
    }

    let own = |file: &Path| file.ends_with("wayland.sock");
    let socket = world.sockets().into_iter().find(|file| own(file)).unwrap();
    reach(&socket).unwrap();
    // The pipe of the context: only the compositor has its other end.
    let keeper = world.keeper();
    let children = below(keeper);
    let ours = [vec![keeper, holder.pid()], children.clone()].concat();
    let read: Vec<_> = ours.into_iter().flat_map(|pid| pipes(pid, '0')).collect();
    let mut context = pipes(keeper, '1');
    context.retain(|pipe| !read.contains(pipe));
    assert_eq!(context.len(), 1, "{context:?}");
    for child in children {
        assert!(!pipes(child, '1').contains(&context[0]), "process {child}");
    }

    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn the_context_ends_with_a_killed_keeper() {
    let world = World::new("context");
    let compositor = Compositor::new(&world);
    world.gate("home/Box/gate");
    world.shell("home/Box/hold", "echo > up; read _ < gate");
    let command = crcr(&world, &compositor.socket, &["run", "@home/Box/hold"]);
    let mut holder = world.start(command);
    holder.until("the first program", || world.exists("home/Box/up"));
    let mut sockets = world.sockets().into_iter();
    let socket = sockets.find(|file| file.ends_with("wayland.sock")).unwrap();
    reach(&socket).unwrap();
    kill(world.keeper(), Signal::KILL);
    until(10, "a compositor that takes no new client", || {
        reach(&socket).is_err()
    });
    world.gone(10);
    // The next start removes what is left.
    world.shell("home/Box/end", "exit 0");
    world.ok(&["run", "@home/Box/end"]);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn without_a_display_the_program_starts() {
    let world = World::new("windowless");
    world.shell(
        "home/Box/env",
        "echo \"<$DISPLAY$WAYLAND_DISPLAY>\" >&2; ls -A $XDG_RUNTIME_DIR >&2",
    );
    let run = |name: &str, value: &str| {
        let mut command = world.crcr(&["run", "--json", "@home/Box/env"]);
        command.env(name, value);
        let run = world.start(command).finish();
        assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
        assert!(
            run.err.contains("<>\n") && !run.err.contains("wayland-0"),
            "{}",
            run.err
        );
        world.clean();
        run.out
    };
    assert!(run("DISPLAY", ":0").contains("x11_no_window"));
    let silent = run("WAYLAND_DISPLAY", "gone");
    assert!(
        !silent.contains("x11_") && !silent.contains("wayland_"),
        "{silent}"
    );
}
