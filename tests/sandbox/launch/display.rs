//! Windows on an invisible compositor, and starts without one.
use crate::sandbox::world::{Compositor, World, X11, below, kill, reach, until, xwaylands};
use rustix::process::Signal;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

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

/// The kinds of the sockets that a process holds, as `/proc/net/unix` of `net` calls them.
fn kinds(pid: i32, net: i32) -> Vec<String> {
    let table = fs::read_to_string(format!("/proc/{net}/net/unix")).unwrap();
    let files = fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten();
    let targets = files.filter_map(|file| fs::read_link(file.path()).ok());
    let inodes = targets.filter_map(|target| {
        let text = target.to_str()?.strip_prefix("socket:[")?;
        Some(text.strip_suffix(']')?.to_string())
    });
    let lines = inodes.filter_map(|inode| {
        let mut rows = table.lines().map(|row| row.split_whitespace());
        rows.find_map(|mut row| {
            let kind = row.nth(4)?.to_string();
            (row.nth(1)? == inode).then_some(kind)
        })
    });
    lines.collect()
}

#[test]
#[ignore = "needs a real sandbox, about 10 s"]
fn x11_on_demand() {
    let world = World::new("x11");
    world.program("home/Box/x11", X11);
    let compositor = Compositor::new(&world);
    world.gate("home/Box/gate");
    world.shell("home/Box/hold", "echo \"$DISPLAY\" > up; read _ < gate");
    let command = crcr(&world, &compositor.socket, &["run", "@home/Box/hold"]);
    let mut holder = world.start(command);
    holder.until("the first program", || {
        !world.read("home/Box/up").is_empty()
    });
    assert_eq!(world.read("home/Box/up"), ":0\n");
    let keeper = world.keeper();
    assert!(xwaylands(keeper).is_empty());

    // They join: the same `DISPLAY`, and 20 of them find no server yet.
    let join = |ops: &[&str]| {
        let mut command = world.crcr(&["run", "@home/Box/x11", "--"]);
        command.args(ops);
        world.answers(command, ops)
    };
    let said = join(&["display", "many", "window"]);
    assert_eq!(said, [":0", "20", "window"]);
    let server = xwaylands(keeper);
    assert_eq!(server.len(), 1, "{server:?}");

    // The control channel is the one of packets (0005); the keeper's end shows the number is right.
    assert!(kinds(keeper, keeper).contains(&"0005".into()));
    for net in [keeper, server[0]] {
        let held = kinds(server[0], net);
        assert!(!held.contains(&"0005".into()), "{held:?}");
    }

    let left = Instant::now();
    until(15, "the end of Xwayland", || xwaylands(keeper).is_empty());
    assert!(left.elapsed().as_secs() >= 3, "{:?}", left.elapsed());
    assert_eq!(join(&["window"]), ["window"]);
    let next = xwaylands(keeper);
    assert!(next.len() == 1 && next != server, "{next:?}");

    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
    assert!(!Path::new(&format!("/proc/{}/exe", next[0])).exists());
}

/// The frozen compositor leaves Xwayland in its start.
#[test]
#[ignore = "needs a real sandbox, about 7 s"]
fn a_hanging_xwayland_is_ended() {
    let world = World::new("x11-hanging");
    world.program("home/Box/x11", X11);
    let compositor = Compositor::new(&world);
    world.gate("home/Box/gate");
    world.shell("home/Box/hold", "echo > up; read _ < gate");
    let mut holder = world.start(crcr(&world, &compositor.socket, &["run", "@home/Box/hold"]));
    holder.until("the first program", || world.exists("home/Box/up"));
    let keeper = world.keeper();
    compositor.freeze();

    let client = || {
        let mut command = world.crcr(&["run", "@home/Box/x11", "--"]);
        command.arg("once");
        command
    };
    let start = Instant::now();
    assert_eq!(world.answers(client(), &["once"]), ["closed"]);
    let took = start.elapsed().as_secs();
    assert!((5..9).contains(&took), "{took} s");
    until(2, "no Xwayland", || xwaylands(keeper).is_empty());

    let mut waiting = world.start(client());
    waiting.until("the next Xwayland", || xwaylands(keeper).len() == 1);
    let server = xwaylands(keeper);
    world.ok(&["stop", "@home/Box"]);
    waiting.finish();
    holder.finish();
    world.clean();
    assert!(!Path::new(&format!("/proc/{}/exe", server[0])).exists());
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_killed_keeper_takes_xwayland_with_it() {
    let world = World::new("x11-killed");
    world.program("home/Box/x11", X11);
    world.gate("home/Box/gate");
    let compositor = Compositor::new(&world);
    let args = ["run", "@home/Box/x11", "--", "hold"];
    let mut holder = world.start(crcr(&world, &compositor.socket, &args));
    holder.until("the X11 client", || !world.read("home/Box/up").is_empty());
    let keeper = world.keeper();
    let server = xwaylands(keeper);
    assert_eq!(server.len(), 1, "{server:?}");
    kill(keeper, Signal::KILL);
    until(10, "no Xwayland", || {
        !Path::new(&format!("/proc/{}/exe", server[0])).exists()
    });
    world.gone(10);
    // The next start removes what is left.
    world.shell("home/Box/end", "exit 0");
    world.ok(&["run", "@home/Box/end"]);
    world.clean();
}

/// Without its compositor Xwayland ends at once.
#[test]
#[ignore = "needs a real sandbox"]
fn a_failing_xwayland_hangs_no_client() {
    let world = World::new("x11-failing");
    world.program("home/Box/x11", X11);
    let compositor = Compositor::new(&world);
    world.gate("home/Box/gate");
    world.shell("home/Box/hold", "echo > up; read _ < gate");
    let args = ["run", "--json", "@home/Box/hold"];
    let mut holder = world.start(crcr(&world, &compositor.socket, &args));
    holder.until("the first program", || world.exists("home/Box/up"));
    drop(compositor);

    let start = Instant::now();
    let mut command = world.crcr(&["run", "@home/Box/x11", "--"]);
    command.arg("fails");
    let said = world.answers(command, &["fails"]);
    assert_eq!(said, ["closed closed closed refused"]);
    assert!(start.elapsed().as_secs() < 15);

    let ticks = || {
        let all = below(world.keeper()).into_iter();
        let stats = all.filter_map(|pid| fs::read_to_string(format!("/proc/{pid}/stat")).ok());
        let times = stats.map(|stat| {
            let fields = stat.rsplit(')').next().unwrap().split_whitespace();
            let times = fields.skip(11).take(2);
            times.map(|time| time.parse::<u64>().unwrap()).sum::<u64>()
        });
        times.sum::<u64>()
    };
    let before = ticks();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(ticks() - before <= 5, "busy loop");

    world.open_gate("home/Box/gate");
    let run = holder.finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert_eq!(run.out.matches("xwayland_failed").count(), 1, "{}", run.out);
    world.clean();
}
