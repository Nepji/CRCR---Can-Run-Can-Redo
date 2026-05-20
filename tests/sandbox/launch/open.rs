//! `crcr open` with KWrite on an invisible compositor.
use crate::sandbox::world::{Compositor, Launch, World, kill, until};
use rustix::process::Signal;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const COPIES: &str = "home/.local/share/crcr/open";

struct Desk {
    world: World,
    compositor: Compositor,
}

impl Desk {
    fn new(name: &str) -> Desk {
        let world = World::new(name);
        world.write(
            "config/mimeapps.list",
            "[Default Applications]\ntext/plain=org.kde.kwrite.desktop;\n",
        );
        let compositor = Compositor::new(&world);
        Desk { world, compositor }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.world.crcr(args);
        command.env("WAYLAND_DISPLAY", &self.compositor.socket);
        command
    }

    /// Opens `home/Docs/NAME` and waits for its viewer; also the viewer's copy.
    #[track_caller]
    fn open(&self, name: &str) -> (Launch, i32, PathBuf) {
        self.open_with(name, self.command(&["open", &format!("@home/Docs/{name}")]))
    }

    #[track_caller]
    fn open_with(&self, name: &str, command: Command) -> (Launch, i32, PathBuf) {
        self.world.write(&format!("home/Docs/{name}"), "text\n");
        let mut client = self.world.start(command);
        client.until("the viewer", || viewer(name).is_some());
        let copy = self
            .copies()
            .into_iter()
            .find(|copy| copy.join("file").join(name).exists());
        (client, viewer(name).unwrap(), copy.expect("the copy"))
    }

    fn copies(&self) -> Vec<PathBuf> {
        let all = fs::read_dir(self.world.at(COPIES))
            .into_iter()
            .flatten()
            .flatten();
        let all = all.filter(|entry| entry.file_name() != ".lock");
        all.map(|entry| entry.path()).collect()
    }

    /// The runtime folder of a copy.
    fn runtime(&self, copy: &Path) -> PathBuf {
        let held = copy.join("file").metadata().unwrap();
        self.world
            .at(&format!("run/crcr/{:x}-{:x}", held.dev(), held.ino()))
    }

    /// Without another command: the keeper does it.
    #[track_caller]
    fn deleted(&self, copy: &Path, runtime: &Path) {
        until(10, "the copy to go", || !copy.exists() && !runtime.exists());
    }
}

/// The process that shows the copy `name`, as `/proc` sees it.
fn viewer(name: &str) -> Option<i32> {
    let inside = format!("/sandbox/{name}");
    let all = fs::read_dir("/proc").unwrap().flatten();
    all.filter_map(|entry| {
        let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
        let line = fs::read(entry.path().join("cmdline")).ok()?;
        let mut args = line.split(|&byte| byte == 0);
        let program = args.next()?;
        (program.ends_with(b"kwrite") && args.any(|arg| arg == inside.as_bytes())).then_some(pid)
    })
    .next()
}

/// R5.
#[test]
#[ignore = "needs a real sandbox, KWin and KWrite"]
fn two_viewers_and_a_run_leave_each_other_alone() {
    let desk = Desk::new("open-two");
    let (first, one, copy) = desk.open("r5-one.txt");
    let (second, two, other) = desk.open("r5-two.txt");
    desk.world.shell("home/Box/true", "exit 0");
    desk.world.ok(&["run", "@home/Box/true"]);
    assert!(copy.join("file/r5-one.txt").exists() && other.join("file/r5-two.txt").exists());
    let (held, kept) = (desk.runtime(&copy), desk.runtime(&other));
    kill(one, Signal::KILL);
    first.finish();
    desk.deleted(&copy, &held);
    assert!(other.join("file/r5-two.txt").exists() && viewer("r5-two.txt").is_some());
    kill(two, Signal::KILL);
    second.finish();
    desk.deleted(&other, &kept);
    desk.world.gone(10);
}

/// R6.
#[test]
#[ignore = "needs a real sandbox, KWin and KWrite"]
fn the_copy_goes_however_the_viewer_ends() {
    let desk = Desk::new("open-end");
    for way in ["closed", "interrupted", "left", "locked"] {
        let name = format!("r6-{way}.txt");
        let (client, pid, copy) = desk.open(&name);
        let runtime = desk.runtime(&copy);
        match way {
            "closed" => kill(pid, Signal::TERM),
            "interrupted" => kill(client.pid(), Signal::INT),
            "left" => {
                kill(client.pid(), Signal::KILL);
                until(10, "the client's end", || {
                    !Path::new(&format!("/proc/{}/exe", client.pid())).exists()
                });
                // As any program, the viewer outlives its client; its copy with it.
                assert!(viewer(&name).is_some() && copy.exists());
                kill(pid, Signal::TERM);
            }
            _ => {
                let rubbish = copy.join("file/rubbish");
                fs::create_dir(&rubbish).unwrap();
                for folder in [rubbish, copy.join("file")] {
                    fs::set_permissions(folder, Permissions::from_mode(0o000)).unwrap();
                }
                kill(pid, Signal::TERM);
            }
        }
        desk.deleted(&copy, &runtime);
        drop(client);
        desk.world.gone(10);
    }
}

/// R7.
#[test]
#[ignore = "needs a real sandbox, KWin and KWrite"]
fn the_next_command_deletes_what_a_killed_keeper_left() {
    let desk = Desk::new("open-left");
    desk.world.shell("home/Box/true", "exit 0");
    let run = || desk.world.crcr(&["run", "@home/Box/true"]);
    let left = |name: &str| {
        let (client, _, copy) = desk.open(name);
        let runtime = desk.runtime(&copy);
        let keeper = desk.world.keeper();
        // The client first: a living one sweeps after it has lost its keeper.
        kill(client.pid(), Signal::KILL);
        client.finish();
        kill(keeper, Signal::KILL);
        desk.world.gone(10);
        assert!(
            copy.join("file").join(name).exists(),
            "nobody is left to delete it"
        );
        (copy, runtime)
    };

    let (copy, runtime) = left("r7-open.txt");
    let (client, pid, next) = desk.open("r7-next.txt");
    assert!(!copy.exists() && !runtime.exists() && next.exists());
    let held = desk.runtime(&next);
    kill(pid, Signal::KILL);
    client.finish();
    desk.deleted(&next, &held);

    let (copy, runtime) = left("r7-run.txt");
    assert_eq!(desk.world.start(run()).finish().code(), 0);
    assert!(!copy.exists() && !runtime.exists());

    // As after a reboot.
    let (copy, _) = left("r7-boot.txt");
    fs::create_dir(desk.world.at("run2")).unwrap();
    fs::set_permissions(desk.world.at("run2"), Permissions::from_mode(0o700)).unwrap();
    let mut command = run();
    command.env("XDG_RUNTIME_DIR", desk.world.at("run2"));
    assert_eq!(desk.world.start(command).finish().code(), 0);
    assert!(!copy.exists());
}

/// R8.
#[test]
#[ignore = "needs a real sandbox"]
fn x11_alone_starts_nothing() {
    let world = World::new("open-x11");
    world.write(
        "config/mimeapps.list",
        "[Default Applications]\ntext/plain=org.kde.kwrite.desktop;\n",
    );
    world.write("home/Docs/r8.txt", "text\n");
    let mut command = world.crcr(&["--json", "open", "@home/Docs/r8.txt"]);
    command.env("DISPLAY", ":77");
    world.start(command).finish().refused(125, "x11_only");
    world.gone(10);
    let left: Vec<_> = fs::read_dir(world.at(COPIES))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, [".lock"]);
}

/// R9. Starts nothing.
#[test]
#[ignore = "needs an installed KWrite"]
fn a_plan_and_a_refusal_write_nothing() {
    let world = World::new("open-plan");
    world.write(
        "config/mimeapps.list",
        "[Default Applications]\ntext/plain=org.kde.kwrite.desktop;\n",
    );
    for name in ["a.txt", "a.exe", "a.crcr-unknown"] {
        world.write(&format!("home/Docs/{name}"), "text\n");
    }
    let plan = world.run(&["open", "--plan", "@home/Docs/a.txt"]);
    assert_eq!(plan.code(), 0, "{}{}", plan.out, plan.err);
    for (name, code) in [("a.exe", "use_run"), ("a.crcr-unknown", "no_viewer")] {
        let file = format!("@home/Docs/{name}");
        for args in [
            &["--json", "open", &file][..],
            &["--json", "open", "--plan", &file],
        ] {
            world.run(args).refused(125, code);
        }
    }
    assert!(!world.exists(COPIES));
}

/// R10.
#[test]
#[ignore = "needs a real sandbox, KWin and KWrite"]
fn a_viewer_is_no_known_sandbox_and_its_code_counts() {
    let desk = Desk::new("open-code");
    let known = desk.world.read("config/crcr/sandboxes.toml");
    assert!(!known.is_empty());
    let (client, pid, copy) = desk.open("r10.txt");
    let status = desk.world.ok(&["status", "--json"]);
    assert!(!status.out.contains("crcr/open"), "{}", status.out);
    assert_eq!(desk.world.read("config/crcr/sandboxes.toml"), known);
    let runtime = desk.runtime(&copy);
    kill(pid, Signal::KILL);
    assert_eq!(client.finish().code(), 128 + libc::SIGKILL);
    desk.deleted(&copy, &runtime);
    assert_eq!(desk.world.read("config/crcr/sandboxes.toml"), known);
    assert_eq!(desk.world.read("home/Docs/r10.txt"), "text\n");
}
