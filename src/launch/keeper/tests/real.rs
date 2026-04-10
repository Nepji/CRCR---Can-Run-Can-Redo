//! Hung stages, swapped folders, sudden deaths. Those with a sandbox need a real `bwrap`.
use super::*;
use crate::launch::args::Bwrap;
use rustix::process::{Pid, Signal, kill_process, pidfd_send_signal};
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
    let request = Request {
        file: file.canonicalize().unwrap(),
        args: vec![],
        engine: None,
        once: false,
        viewer: false,
    };
    let root = find_root(&request.file).unwrap();
    let plan = plan::make_in(request, root, &[]).unwrap();
    let mut bwrap = args::build(&plan, &Given::default()).unwrap();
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
        let mut keeper = command.arg("__keeper").stdin(theirs).spawn().unwrap();
        drop(command);
        let message = Handover {
            version: VERSION.trim().into(),
            file: "/nowhere".into(),
            args: vec![],
            engine: None,
            once: false,
            viewer: false,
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
    assert_eq!(answer(&channel), FromKeeper::Stopped {});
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
        let mut sandbox = Sandbox::spawn(&path, &own).unwrap();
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
        finish::end(&mut sandbox, 0, &[]).unwrap();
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
        let mut sandbox = Sandbox::spawn(&path, &binary()).unwrap();
        let ready = sandbox.ready(
            dir.as_fd(),
            &found("bwrap"),
            bwrap,
            &quiet.cancel(),
            &LIMITS,
        );
        finish::end(&mut sandbox, 5000, &[]).unwrap();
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
        assert_eq!(answer(&next), FromKeeper::Stopped {}, "after {wait} ms");
        world.drop_half_written_records();
        world.clean();
    }
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn the_record_holds_back_the_next_start() {
    let world = World::new("record");
    let file = world.program("home/Box/run.sh");
    let (path, dir, bwrap) = built(&world, &file);
    let quiet = Quiet::new();
    let mut sandbox = Sandbox::spawn(&path, &binary()).unwrap();
    let ready = sandbox.ready(
        dir.as_fd(),
        &found("bwrap"),
        bwrap,
        &quiet.cancel(),
        &LIMITS,
    );
    if let Err(error) = ready {
        finish::end(&mut sandbox, 0, &[]).unwrap();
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
    finish::end(&mut sandbox, 0, &[]).unwrap();
    assert_eq!((early, late, ended), (Err("busy"), Ok(()), Ok(1)));
    world.gone(Duration::from_secs(2));
}
