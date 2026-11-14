//! Hung stages, swapped folders, sudden deaths. Those with a sandbox need a real `bwrap`.
use super::*;
use crate::launch::args::Bwrap;
use crate::launch::network::Network;
use rustix::process::{Pid, Signal, kill_process, pidfd_send_signal};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

const SHORT: Limits = Limits {
    stage: Duration::from_millis(500),
    ready: Duration::from_millis(500),
};

/// Descriptors that stay silent as long as this lives.
struct Quiet(UnixStream, #[expect(dead_code)] UnixStream);

impl Quiet {
    fn new() -> Quiet {
        let (ours, theirs) = UnixStream::pair().unwrap();
        Quiet(ours, theirs)
    }

    fn cancel(&self) -> Cancel<'_> {
        Cancel {
            client: self.0.as_fd(),
            signals: self.0.as_fd(),
        }
    }
}

fn found(name: &str) -> Tools {
    Tools {
        nft: None,
        bwrap: encode_path(&tools::find(name).unwrap()),
    }
}

/// The unit of `file` as `serve` builds it, with a folder for its sockets.
fn built(world: &World, file: &Path) -> (PathBuf, OwnedFd, Bwrap) {
    built_with(world, file, &Given::default())
}

fn built_with(world: &World, file: &Path, given: &Given) -> (PathBuf, OwnedFd, Bwrap) {
    let request = Request {
        file: file.canonicalize().unwrap(),
        on_c: None,
        args: vec![],
        engine: None,
        once: false,
        viewer: false,
        expect: None,
    };
    let root = find_root(&request.file).unwrap();
    let plan = plan::make_in(request, root, &[]).unwrap();
    let mut bwrap = args::build(&plan, given).unwrap();
    // `build` gives the running binary, which is this test.
    let own = File::open(binary()).unwrap();
    *mounted(&mut bwrap, "/run/crcr") = own.into();
    let runtime = File::open(world.runtime()).unwrap();
    let dir = lock::make(runtime.as_fd(), &plan.unit.id).unwrap();
    (world.runtime().join(&plan.unit.id), dir, bwrap)
}

/// The descriptor that is mounted at `place`.
fn mounted<'a>(bwrap: &'a mut Bwrap, place: &str) -> &'a mut OwnedFd {
    let at = bwrap.args.iter().position(|arg| arg == place).unwrap();
    let number = bwrap.args[at - 1].strip_prefix('@').unwrap();
    &mut bwrap.files[number.parse::<usize>().unwrap()]
}

fn part(error: &Error) -> &str {
    assert_eq!(error.code, "build_failed", "{error:?}");
    &error.args[0].1
}

#[test]
fn only_a_packet_socket_is_a_client() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut closed = Command::new("/bin/sh");
    closed.args(["-c", r#"exec "$0" "$@" <&-"#]).arg(binary());
    let mut pipe = Command::new(binary());
    pipe.stdin(Stdio::piped());
    let mut stream = Command::new(binary());
    stream.stdin(OwnedFd::from(theirs));
    for mut keeper in [closed, pipe, stream] {
        let begin = Instant::now();
        let mut keeper = keeper.arg("__keeper").stderr(Stdio::null()).spawn();
        // `wait` alone would close the pipe first.
        let keeper = keeper.as_mut().unwrap();
        let code = loop {
            if let Some(status) = keeper.try_wait().unwrap() {
                break status.code();
            }
            if begin.elapsed() > Duration::from_secs(5) {
                keeper.kill().unwrap();
                keeper.wait().unwrap();
                panic!("it waits for a client");
            }
            sleep(Duration::from_millis(5));
        };
        assert_eq!(code, Some(2));
    }
    drop(ours);
}

#[test]
fn a_handover_has_four_or_five_descriptors() {
    for count in [3, 6] {
        let kind = SocketType::SEQPACKET;
        let (ours, theirs) =
            socketpair(AddressFamily::UNIX, kind, SocketFlags::CLOEXEC, None).unwrap();
        let mut command = Command::new(binary());
        // Its sweep must not reach the user's data folder.
        command.env_clear().env("HOME", "/nonexistent");
        let mut keeper = command.arg("__keeper").stdin(theirs).spawn().unwrap();
        drop(command);
        let message = Handover {
            version: VERSION.trim().into(),
            file: "/nowhere".into(),
            on_c: None,
            args: vec![],
            engine: None,
            once: false,
            viewer: false,
            expect: None,
        };
        let null = File::open("/dev/null").unwrap();
        send(ours.as_fd(), &message, &vec![null.as_fd(); count]).unwrap();
        let FromKeeper::Refused { note, exit } = answer(&ours) else {
            panic!("{count} accepted");
        };
        assert_eq!((note.code.as_str(), exit), ("build_failed", 125));
        assert_eq!(note.args["part"], "control channel");
        assert_eq!(note.args["detail"], format!("{count} descriptors"));
        assert_eq!(keeper.wait().unwrap().code(), Some(125));
    }
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn three_hundred_folders_with_a_low_limit() {
    let world = World::new("many");
    let file = world.program("home/Box/run.sh");
    for number in 0..300 {
        let folder = format!("@home/Box/f{number}");
        fs::create_dir(world.at(&folder[1..])).unwrap();
        world.crcr(&["tag", &folder, "no-net"]);
    }
    let own = world.command();
    let mut keeper = Command::new("/bin/sh");
    keeper.env_clear();
    keeper.envs(
        own.get_envs()
            .filter_map(|(name, value)| Some((name, value?))),
    );
    keeper.args(["-c", r#"ulimit -Sn 200; exec "$0" "$@""#]);
    keeper.arg(binary());
    let channel = world.start_with(keeper, &file);
    ran(&channel);
    world.clean();
}

#[test]
#[ignore = "needs root's sh and named sockets; run outside any other sandbox"]
fn a_hung_stage_has_a_limit() {
    let world = World::new("hung");
    let (path, runtime) = (world.at("run"), File::open(world.at("run")).unwrap());
    let script = |name: &str, text: &str| {
        let file = world.program(name);
        fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
        file
    };
    let quiet = Quiet::new();
    let sleeping = script("sleeps", "exec sleep 60");
    let slow_bwrap = Tools {
        nft: None,
        bwrap: encode_path(&sleeping),
    };
    let cases = [
        (sleeping.clone(), false, "stage"),
        (
            script("exits", "echo gone >&2; exit 3"),
            false,
            "bubblewrap",
        ),
        // Stopped once it listens: the connection succeeds, no answer comes.
        (binary(), true, "stage"),
        (binary(), false, "self-check"),
    ];
    for (own, stopped, wrong) in cases {
        let mut sandbox = Sandbox::spawn(&path, &own, None).unwrap();
        if stopped {
            let until = Instant::now() + Duration::from_secs(3);
            while !path.join(stage::SOCKET).exists() {
                assert!(Instant::now() < until, "no socket");
                sleep(Duration::from_millis(5));
            }
            sleep(Duration::from_millis(50));
            pidfd_send_signal(&sandbox.pidfd, Signal::STOP).unwrap();
        }
        let begin = Instant::now();
        let error = sandbox
            .ready(
                runtime.as_fd(),
                &slow_bwrap,
                Bwrap::default(),
                &quiet.cancel(),
                &SHORT,
            )
            .unwrap_err();
        println!("{own:?}, stopped {stopped}: {error:?}");
        assert_eq!(part(&error), wrong);
        assert!(begin.elapsed() < Duration::from_secs(2));
        assert_eq!(sandbox.control.is_some(), own == binary());
        finish::end(&mut sandbox, 0, &[], &mut vec![]).unwrap();
        remove(runtime.as_fd(), &path, &[stage::SOCKET]).unwrap();
    }
    world.gone(Duration::from_secs(2));
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_swapped_folder_is_not_shown() {
    let world = World::new("swap");
    let file = world.program("home/Box/run.sh");
    world.program("home/Box/pub/deep/run.sh");
    world.crcr(&["tag", "@home/Box/pub/deep", "no-net"]);
    let quiet = Quiet::new();
    let deep = world.at("home/Box/pub/deep");
    for wrong in [false, true] {
        let (path, dir, mut bwrap) = built(&world, &file);
        let opened = world.at("home/Box/pub/opened");
        fs::rename(&deep, &opened).unwrap();
        fs::create_dir(&deep).unwrap();
        if wrong {
            // As if the mount had followed the path: this must be seen.
            *mounted(&mut bwrap, "/sandbox/pub/deep") = File::open(&deep).unwrap().into();
        }
        let mut sandbox = Sandbox::spawn(&path, &binary(), None).unwrap();
        let ready = sandbox.ready(
            dir.as_fd(),
            &found("bwrap"),
            bwrap,
            &quiet.cancel(),
            &LIMITS,
        );
        finish::end(&mut sandbox, 5000, &[], &mut vec![]).unwrap();
        println!("wrong {wrong}: {ready:?}");
        match ready {
            // The identity of the opened folder was measured inside.
            Ok(()) => assert!(!wrong, "the other folder is shown"),
            Err(error) => assert_eq!((part(&error), wrong), ("pins", true)),
        }
        fs::remove_dir(&deep).unwrap();
        fs::rename(&opened, &deep).unwrap();
    }
    world.gone(Duration::from_secs(2));
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_client_that_leaves_ends_the_start() {
    let world = World::new("leave");
    let file = world.program("home/Box/run.sh");
    for wait in (0..80).step_by(3) {
        let channel = world.start(&file);
        sleep(Duration::from_millis(wait));
        drop(channel);
        world.clean();
    }
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_killed_keeper_leaves_nothing_that_runs() {
    let world = World::new("killed");
    let file = world.program("home/Box/run.sh");
    for wait in [5, 10, 20, 30, 40, 50, 100, 200] {
        let begin = Instant::now();
        let channel = world.start(&file);
        // The youngest child of this very thread.
        let children = fs::read_to_string("/proc/thread-self/children").unwrap();
        let pid = children.split_whitespace().last().unwrap();
        let line = fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap();
        assert!(line.ends_with("\0__keeper\0"), "{line:?}");
        let pid = pid.parse().unwrap();
        sleep(Duration::from_millis(wait).saturating_sub(begin.elapsed()));
        // Its number is not reused: nobody has waited for it.
        kill_process(Pid::from_raw(pid).unwrap(), Signal::KILL).unwrap();
        let killed = begin.elapsed();
        let left = world.processes();
        // A stage without its keeper waits 5 s.
        world.gone(Duration::from_secs(8));
        println!(
            "killed after {killed:?}, gone after {:?}: {left:?}",
            begin.elapsed()
        );
        world.unlocked();
        drop(channel);
        let next = world.start(&file);
        ran(&next);
        world.drop_half_written_records();
        world.clean();
    }
}

/// Early the start is refused; late only the network is lost.
#[test]
#[ignore = "needs a real pasta, nft and bwrap; run outside any other sandbox"]
fn a_pasta_killed_during_a_start_leaves_nothing_that_runs() {
    let world = World::new("pasta");
    let file = world.program("home/Box/run.sh");
    let numbers = |path: &str| -> Vec<i32> {
        let list = fs::read_to_string(path).unwrap_or_default();
        list.split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect()
    };
    let mut refused = 0;
    for wait in [0, 2, 5, 10, 20, 30, 50, 100] {
        let channel = world.start(&file);
        // The youngest child of this very thread.
        let keeper = *numbers("/proc/thread-self/children").last().unwrap();
        let children = format!("/proc/{keeper}/task/{keeper}/children");
        let until = Instant::now() + Duration::from_secs(10);
        // Not the one that is only asked for `--help`.
        let is_pasta = |pid: &i32| {
            let line = fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            line.contains("\0__stage\0")
        };
        let pasta = loop {
            if let Some(pid) = numbers(&children).into_iter().find(is_pasta) {
                break pid;
            }
            assert!(Instant::now() < until, "no pasta");
            sleep(Duration::from_millis(1));
        };
        sleep(Duration::from_millis(wait));
        // It may have ended with its sandbox already.
        let keeper = Pid::from_raw(keeper).unwrap();
        let killed = processes::child_of(pasta, keeper)
            .is_ok_and(|(pidfd, _)| pidfd_send_signal(&pidfd, Signal::KILL).is_ok());
        let last = loop {
            match answer(&channel) {
                FromKeeper::Refused { note, exit } => {
                    assert!(
                        ["net_failed", "build_failed"].contains(&note.code.as_str()),
                        "{note:?}"
                    );
                    assert_eq!(exit, 125);
                    refused += 1;
                    break note.code;
                }
                FromKeeper::Stopped {} => break "stopped".into(),
                _ => {}
            }
        };
        println!("after {wait} ms, killed {killed}: {last}");
        drop(channel);
        world.gone(Duration::from_secs(8));
        world.clean();
        ran(&world.start(&file));
        world.clean();
    }
    assert!(refused > 0, "no kill came during a start");
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn the_record_holds_back_the_next_start() {
    let world = World::new("record");
    let file = world.program("home/Box/run.sh");
    let (path, dir, bwrap) = built(&world, &file);
    let quiet = Quiet::new();
    let mut sandbox = Sandbox::spawn(&path, &binary(), None).unwrap();
    let ready = sandbox.ready(
        dir.as_fd(),
        &found("bwrap"),
        bwrap,
        &quiet.cancel(),
        &LIMITS,
    );
    if let Err(error) = ready {
        finish::end(&mut sandbox, 0, &[], &mut vec![]).unwrap();
        panic!("{error:?}");
    }
    let record = fs::read_to_string(path.join(processes::RECORD)).unwrap();
    let pid = record.split(' ').next().unwrap();
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|line| line.starts_with("NSpid:"));
    assert_eq!(line.unwrap().split_whitespace().last(), Some("1"));
    // Else `gone` would prove nothing about pid 1.
    let seen = world.processes();
    assert!(
        seen.iter().any(|(seen, _)| seen.to_string() == pid),
        "{seen:?}"
    );

    let runtime = File::open(world.runtime()).unwrap();
    let wait = || processes::wait_gone(runtime.as_fd(), None);
    let first = &sandbox.first.as_ref().unwrap().pidfd;
    // The end of a keeper closes its channel; a stopped pid 1 cannot see it yet.
    pidfd_send_signal(first, Signal::STOP).unwrap();
    sandbox.control = None;
    let early = wait().map_err(|error| error.code);
    pidfd_send_signal(first, Signal::CONT).unwrap();
    let late = wait().map_err(|error| error.code);
    let mut fds = [PollFd::new(first, PollFlags::IN)];
    let ended = poll_until(&mut fds, Instant::now());
    finish::end(&mut sandbox, 0, &[], &mut vec![]).unwrap();
    assert_eq!((early, late, ended), (Err("busy"), Ok(()), Ok(1)));
    world.gone(Duration::from_secs(2));
}

/// Each broken tool ends the sandbox before process 1 is known, so no program can start.
#[test]
#[ignore = "needs a real pasta, nft and bwrap; run outside any other sandbox"]
fn a_network_without_its_rules_starts_nothing() {
    let world = World::new("rules");
    let file = world.program("home/Box/run.sh");
    let script = |name: &str, text: &str| {
        let file = world.program(name);
        fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
        file
    };
    let sleeps = script("sleeps", "exec sleep 60");
    let fails = script("fails", "echo no way >&2; exit 1");
    let skip = "while [ \"$1\" != -- ]; do shift; done; shift";
    let becomes = script("becomes", &format!("{skip}; exec \"$@\""));
    let starts = script("starts", &format!("{skip}; \"$@\"; exit $?"));
    let same = "pasta made no network of its own";
    let not_loaded = "nft did not load the network rules";
    type Change<'a> = Box<dyn Fn(&mut Network) + 'a>;
    let program = |path: &Path| -> Change {
        let path = path.to_path_buf();
        Box::new(move |network| network.program = path.clone())
    };
    let nft = |path: &Path| -> Change {
        let path = path.to_path_buf();
        Box::new(move |network| network.nft = path.clone())
    };
    let rules = |text: &'static str| -> Change { Box::new(move |all| all.rules = text.into()) };
    let cases: [(Change, Option<&str>); 11] = [
        // The control.
        (Box::new(|_| ()), None),
        (
            nft(Path::new("/usr/bin/true")),
            Some("the network rules are not in force"),
        ),
        (
            rules("table inet crcr {}\n"),
            Some("the network rules are not in force"),
        ),
        (rules("table inet crcr {\n"), Some(not_loaded)),
        (nft(&fails), Some(not_loaded)),
        (nft(&sleeps), Some(not_loaded)),
        (program(&world.at("nowhere")), Some("pasta does not start")),
        (program(&fails), Some("no way")),
        (program(&sleeps), Some("pasta did not start the sandbox")),
        (program(&becomes), Some(same)),
        (program(&starts), Some(same)),
    ];
    let quiet = Quiet::new();
    for (number, (change, reason)) in cases.into_iter().enumerate() {
        let mut network = network::prepare("/unit").unwrap();
        change(&mut network);
        let given = Given {
            resolv_conf: Some(&network.resolv_conf),
            ..Given::default()
        };
        let (path, dir, bwrap) = built_with(&world, &file, &given);
        let tools = Tools {
            nft: Some(encode_path(&network.nft)),
            ..found("bwrap")
        };
        let result = Sandbox::spawn(&path, &binary(), Some(network)).and_then(|mut sandbox| {
            let ready = sandbox.ready(dir.as_fd(), &tools, bwrap, &quiet.cancel(), &LIMITS);
            let known = sandbox.first.is_some();
            finish::end(&mut sandbox, 5000, &[], &mut vec![]).unwrap();
            assert_eq!(known, ready.is_ok(), "case {number}");
            ready
        });
        println!("case {number}: {result:?}");
        let said = result
            .as_ref()
            .err()
            .map(|error| (error.code, error.args[0].1.as_str()));
        assert_eq!(
            said,
            reason.map(|reason| ("net_failed", reason)),
            "case {number}"
        );
        let _ = fs::remove_file(path.join(stage::SOCKET));
        world.gone(Duration::from_secs(2));
    }
}

/// The compositor of the `sandbox` tests: a viewer needs a display.
struct Display(std::process::Child, PathBuf);

impl Display {
    fn new(world: &World) -> Display {
        let folder = world.at("compositor");
        fs::create_dir_all(&folder).unwrap();
        let script = include_str!("../../../../tests/sandbox/probes/compositor.py");
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-I", "-c", script]).arg(&folder);
        command.env_clear().env("PATH", "/usr/bin");
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let display = Display(command.spawn().unwrap(), folder.join("wayland-0"));
        let dir = File::open(&folder).unwrap();
        // The whole path is too long for an address.
        let short = format!("/proc/self/fd/{}/wayland-0", dir.as_raw_fd());
        let until = Instant::now() + Duration::from_secs(30);
        while UnixStream::connect(&short).is_err() {
            assert!(Instant::now() < until, "no compositor");
            sleep(Duration::from_millis(20));
        }
        display
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the "viewer" sees. argv: an address and an abstract name the host reaches, paths it must not see.
const SEEN: &str = r#"
import os, socket, sys
def reached(family, address):
    try:
        socket.socket(family).connect(address)
        return True
    except OSError:
        return False
run = "/run/user/%d" % os.getuid()
print(os.listdir("/sandbox"))
print(open("/sandbox/note").read())
print(os.getcwd())
print([name for _, name in socket.if_nameindex()])
print(reached(socket.AF_INET, ("127.0.0.1", int(sys.argv[1]))))
print(reached(socket.AF_UNIX, "\0" + sys.argv[2]))
print([n for n in ("DISPLAY", "PULSE_SERVER", "DBUS_SESSION_BUS_ADDRESS") if n in os.environ])
print(os.path.exists(run + "/pulse"), os.path.exists(run + "/bus"))
print(os.listdir("/home/user"))
open("/home/user/new", "w").close()
print([path for path in sys.argv[3:] if os.path.exists(path)])
"#;

/// R1 to R4. The command has no way to name a viewer, so the request is made by hand.
#[test]
#[ignore = "needs a real bwrap and KWin; run outside any other sandbox"]
fn a_viewer_sees_only_its_copy() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    let world = World::new("viewer");
    let display = Display::new(&world);
    let copy = |id: &str| {
        let file = world.at(&format!("home/.local/share/crcr/open/{id}/file/note"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "the text").unwrap();
        file
    };
    let (file, other) = (copy(&"a".repeat(32)), copy(&"b".repeat(32)));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let name = format!("crcr-test-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).unwrap();
    let _abstract = UnixListener::bind_addr(&address).unwrap();
    // The controls: without a sandbox both are reached.
    std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    UnixStream::connect_addr(&address).unwrap();

    let held = file.parent().unwrap().metadata().unwrap();
    let above = File::open(world.at("run/crcr")).unwrap();
    let folder = format!("{:x}-{:x}", held.dev(), held.ino());
    let runtime = lock::make(above.as_fd(), &folder).unwrap();
    let lock = lock::lock(runtime.as_fd()).unwrap();

    let mut args: Vec<OsString> = ["/usr/bin/python3", "-I", "-c", SEEN, &port, &name]
        .map(Into::into)
        .into();
    let hidden = [world.at("home"), world.at("home/Docs"), other];
    args.extend(hidden.map(|path| path.into_os_string()));
    let request = Request {
        file: file.clone(),
        on_c: None,
        args,
        engine: None,
        once: false,
        viewer: true,
        expect: None,
    };
    let mut keeper = world.command();
    keeper.env("WAYLAND_DISPLAY", &display.1);
    keeper
        .env("DISPLAY", ":77")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere");
    let null = File::open("/dev/null").unwrap();
    let said = File::create(world.at("said")).unwrap();
    let files = [null.as_fd(), said.as_fd(), said.as_fd()];
    let channel = hand_over(keeper, &request, &files, lock).unwrap();
    loop {
        match answer(&channel) {
            FromKeeper::Stopped {} => break,
            FromKeeper::Warning { note } => assert_ne!(note.code, "silent", "{note:?}"),
            FromKeeper::Exited { code, .. } => assert_eq!(code, Some(0)),
            FromKeeper::Refused { note, .. } => panic!("{note:?}"),
            _ => {}
        }
    }
    let seen = fs::read_to_string(world.at("said")).unwrap();
    let expected = "['note']\nthe text\n/\n['lo']\nFalse\nFalse\n[]\nFalse False\n[]\n[]\n";
    assert_eq!(seen, expected);
    world.gone(Duration::from_secs(5));
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_plan_other_than_the_shown_one_starts_nothing() {
    let world = World::new("expect");
    let file = world.program("home/Box/run.sh");
    fs::write(&file, "#!/bin/sh\necho > mark\n").unwrap();
    let file = file.canonicalize().unwrap();
    let shown = |file: &Path| {
        let request = Request {
            file: file.into(),
            on_c: None,
            args: vec![],
            engine: None,
            once: false,
            viewer: false,
            expect: None,
        };
        let root = find_root(file).unwrap();
        plan::make_in(request, root, &[]).unwrap().expect()
    };
    let other = world.program("home/Box/other.sh").canonicalize().unwrap();
    let channel = world.hand(world.command(), &file, Some(shown(&other)));
    match answer(&channel) {
        FromKeeper::Refused { note, exit } => {
            assert_eq!((note.code.as_str(), exit), ("plan_changed", 125));
        }
        other => panic!("{other:?}"),
    }
    world.clean();
    assert!(!world.at("home/Box/mark").exists());

    ran(&world.hand(world.command(), &file, Some(shown(&file))));
    assert!(world.at("home/Box/mark").exists());
    world.clean();
}
