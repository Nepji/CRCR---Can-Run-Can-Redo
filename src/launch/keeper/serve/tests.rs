//! The loop against a fake supervisor and fake clients on socket pairs.
use super::super::chain::tests::{channel, sandbox};
use super::super::processes::First;
use super::*;
use crate::launch::network::Network;
use crate::store::lock::Hold;
use rustix::net::{Shutdown, shutdown};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use rustix::pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, unlockpt};
use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;

mod ends;

/// Longest life of such a copy, see `end`.
const COPY: Duration = Duration::from_secs(1);

struct World {
    keeper: Keeper,
    /// The side of the supervisor.
    inside: OwnedFd,
    signals: OwnedFd,
    /// Keeps the listener and `signals` quiet.
    quiet: [OwnedFd; 2],
    folder: PathBuf,
    process: OwnedFd,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = pidfd_send_signal(&self.process, Signal::KILL);
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl World {
    fn new(name: &str) -> World {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("serve-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("unit")).unwrap();
        let runtime: OwnedFd = File::open(&folder).unwrap().into();
        let (control, inside) = channel();
        let (listener, one) = channel();
        let (signals, two) = channel();
        let bwrap = Command::new("/bin/sleep")
            .arg("60")
            .process_group(0)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = Pid::from_child(&bwrap);
        let open = || pidfd_open(pid, PidfdFlags::empty()).unwrap();
        let mut sandbox = sandbox(bwrap, control);
        sandbox.first = Some(First {
            pidfd: open(),
            pid: pid.as_raw_pid(),
            start: 0,
        });
        let running = lock::running(runtime.as_fd(), Hold::Shared).unwrap();
        let unit = Known {
            id: "unit".into(),
            once: false,
            folder: "/root/unit".into(),
            engine: "native".into(),
            limits: vec!["no-net".into()],
            access: None,
            hints: vec![Note {
                code: "hint_possible".into(),
                args: [("limit".into(), "no-net".into())].into(),
            }],
        };
        fs::write(folder.join("unit").join(SOCKET), "").unwrap();
        let place = Place {
            dir: File::open(folder.join("unit")).unwrap().into(),
            path: folder.join("unit"),
            listener,
            inode: 0,
            context: None,
            runtime,
        };
        let lock = lock::take(place.runtime.as_fd(), "lock", COPY).unwrap();
        let mut keeper = Keeper::new(
            sandbox,
            place,
            unit,
            vec![("A".into(), "b".into())],
            vec![],
            vec![],
            running.unwrap(),
            lock,
        );
        keeper.lock = None;
        World {
            keeper,
            inside,
            signals,
            quiet: [one, two],
            process: open(),
            folder,
        }
    }

    fn client(&mut self) -> OwnedFd {
        let (ours, theirs) = channel();
        self.keeper.clients.push(Client {
            channel: theirs,
            joined: true,
            job: None,
            terminal: None,
            silent_until: None,
        });
        ours
    }

    fn turn(&mut self) {
        while self.keeper.turn(&self.signals, Duration::ZERO) {}
    }

    /// A client whose program runs.
    fn running(&mut self) -> OwnedFd {
        let client = self.client();
        say(&client, &join());
        self.turn();
        let Some(ToSupervisor::Start { job, .. }) = heard(&self.inside) else {
            panic!("no start");
        };
        send(self.inside.as_fd(), &FromSupervisor::Started { job }, &[]).unwrap();
        self.turn();
        assert_eq!(heard(&client), Some(FromKeeper::Started { joined: true }));
        client
    }
}

fn join() -> FromClient {
    FromClient::Join {
        program: "/root/unit/a".into(),
        argv: vec!["/sandbox/unit/a".into()],
        cwd: "/sandbox/unit".into(),
        engine: "native".into(),
        limits: vec!["no-net".into()],
        access: None,
        window: false,
    }
}

fn windowed() -> FromClient {
    let mut message = join();
    if let FromClient::Join { window, .. } = &mut message {
        *window = true;
    }
    message
}

/// A join takes three descriptors.
fn say(client: &OwnedFd, message: &FromClient) {
    let count = if matches!(message, FromClient::Join { .. }) {
        3
    } else {
        0
    };
    say_with(client, message, count);
}

fn say_with(client: &OwnedFd, message: &FromClient, count: usize) {
    let null = File::open("/dev/null").unwrap();
    send(client.as_fd(), message, &vec![null.as_fd(); count]).unwrap();
}

/// None: nothing came, or the other side is gone.
fn heard<T: DeserializeOwned>(from: &OwnedFd) -> Option<T> {
    let mut fds = [PollFd::new(from, PollFlags::IN)];
    let until = Instant::now() + Duration::from_millis(50);
    if poll_until(&mut fds, until) != Ok(1) {
        return None;
    }
    receive(from.as_fd(), MAX_PACKET).ok()?.map(|(it, _)| it)
}

/// Not only closed: a process that another test starts may hold a copy until its `exec`.
fn end(channel: &OwnedFd) {
    shutdown(channel, Shutdown::Both).unwrap();
}

fn hung_up(channel: &OwnedFd) -> bool {
    let mut fds = [PollFd::new(channel, PollFlags::empty())];
    poll_until(&mut fds, Instant::now() + COPY) == Ok(1)
}

/// Whether nobody holds `running`.
fn is_free(runtime: &OwnedFd) -> bool {
    let until = Instant::now() + COPY;
    while lock::running(runtime.as_fd(), Hold::Exclusive)
        .unwrap()
        .is_none()
    {
        if Instant::now() > until {
            return false;
        }
        thread::sleep(LOCK_STEP);
    }
    true
}

#[track_caller]
fn refusal(client: &OwnedFd) -> String {
    match heard(client) {
        Some(FromKeeper::Refused { note, .. }) => note.code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_supervisor_that_lies_ends_the_sandbox() {
    let exited = |job, code, signal| FromSupervisor::Exited { job, code, signal };
    let notice = |length| FromSupervisor::Notice {
        notice: Notice::GpuSoftware,
        reason: "a".repeat(length),
    };
    // Job 1 runs.
    let cases = [
        (vec![FromSupervisor::Started { job: 1 }], false),
        (vec![FromSupervisor::Started { job: 7 }], false),
        (
            vec![FromSupervisor::StartFailed { job: 1, errno: 2 }],
            false,
        ),
        (vec![exited(7, Some(0), None)], false),
        (vec![exited(1, None, None)], false),
        (vec![exited(1, Some(1), Some(1))], false),
        (vec![exited(1, None, Some(65))], false),
        (vec![exited(1, Some(256), None)], false),
        (
            vec![exited(1, Some(0), None), exited(1, Some(0), None)],
            false,
        ),
        (vec![notice(201)], false),
        (vec![notice(200)], true),
        (vec![exited(1, Some(255), None)], true),
        (vec![exited(1, None, Some(9))], true),
    ];
    for (messages, good) in cases {
        let mut world = World::new("lies");
        let _client = world.running();
        for message in &messages {
            send(world.inside.as_fd(), message, &[]).unwrap();
        }
        world.turn();
        assert_eq!(world.keeper.stop, (!good).then_some(0), "{messages:?}");
        assert_eq!(world.keeper.sandbox.control.is_some(), good);
    }
    let ready = r#"{"v":1,"msg":{"type":"ready"}}"#;
    let long = " ".repeat(MAX_HOSTILE + 1);
    for bytes in [
        "",
        ".",
        "x{}",
        ".{}",
        "+{}",
        &format!(".{ready}"),
        &format!(".{long}"),
    ] {
        let mut world = World::new("bytes");
        let _client = world.running();
        rustix::io::write(&world.inside, bytes.as_bytes()).unwrap();
        world.turn();
        assert_eq!(world.keeper.stop, Some(0), "{bytes:?}");
    }
    let mut world = World::new("descriptor");
    let _client = world.running();
    let null = File::open("/dev/null").unwrap();
    let idle = FromSupervisor::Idle {};
    send(world.inside.as_fd(), &idle, &[null.as_fd()]).unwrap();
    world.turn();
    assert_eq!(world.keeper.stop, Some(0));
}

#[test]
fn a_flood_from_inside_is_not_kept() {
    let mut world = World::new("flood");
    let client = world.running();
    let notice = FromSupervisor::Notice {
        notice: Notice::GpuSoftware,
        reason: "a".repeat(200),
    };
    for _ in 0..5000 {
        send(world.inside.as_fd(), &notice, &[]).unwrap();
        world.keeper.turn(&world.signals, Duration::ZERO);
    }
    let first = heard(&client);
    assert!(matches!(first, Some(FromKeeper::Warning { .. })));
    assert_eq!(heard::<FromKeeper>(&client), None);
    assert_eq!(world.keeper.noticed.len(), 1);
    assert_eq!((world.keeper.clients.len(), world.keeper.stop), (1, None));
}

#[test]
fn nothing_starts_for_a_client_that_is_gone() {
    let mut world = World::new("gone");
    let client = world.client();
    say(&client, &join());
    end(&client);
    world.turn();
    assert_eq!(heard::<ToSupervisor>(&world.inside), None);
    // Gone between `start` and `started`.
    let client = world.client();
    say(&client, &join());
    world.turn();
    end(&client);
    world.turn();
    let start = heard(&world.inside);
    assert!(matches!(start, Some(ToSupervisor::Start { job: 1, .. })));
    let kill = ToSupervisor::Signal { job: 1, signal: 9 };
    assert_eq!(heard(&world.inside), Some(kill));
    // Later it goes on without its client.
    end(&world.running());
    world.turn();
    assert_eq!(heard::<ToSupervisor>(&world.inside), None);
}

#[test]
fn a_wrong_client_ends_alone() {
    let mut world = World::new("wrong");
    let other = world.running();
    let bad = |change: fn(&mut Vec<String>, &mut String)| {
        let mut message = join();
        if let FromClient::Join { argv, cwd, .. } = &mut message {
            change(argv, cwd);
        }
        message
    };
    let cases = [
        (join(), 2),
        (join(), 5),
        (bad(|argv, _| argv.clear()), 3),
        (bad(|argv, _| argv[0] = "%zz".into()), 3),
        (bad(|_, cwd| *cwd = "/a%00".into()), 3),
        (FromClient::Info {}, 1),
        (FromClient::Stop { grace_ms: 0 }, 1),
        (FromClient::Signal { signal: 0 }, 0),
        (FromClient::Signal { signal: 65 }, 0),
    ];
    for (message, count) in cases {
        let client = world.client();
        say_with(&client, &message, count);
        world.turn();
        assert!(hung_up(&client), "{message:?} with {count}");
        assert_eq!(heard::<FromKeeper>(&client), None);
    }
    // A signal without a program of its own reaches none.
    let client = world.client();
    say(&client, &FromClient::Signal { signal: 15 });
    world.turn();
    assert_eq!(heard::<ToSupervisor>(&world.inside), None);
    assert_eq!((hung_up(&other), world.keeper.stop), (false, None));
    say(&other, &FromClient::Signal { signal: 15 });
    world.turn();
    let signal = ToSupervisor::Signal { job: 1, signal: 15 };
    assert_eq!(heard(&world.inside), Some(signal));
}

#[test]
fn only_the_same_sandbox_can_be_joined() {
    let mut world = World::new("differs");
    let changes: [fn(&mut FromClient); 3] = [
        |message| {
            if let FromClient::Join { engine, .. } = message {
                *engine = "wine".into();
            }
        },
        |message| {
            if let FromClient::Join { limits, .. } = message {
                limits.clear();
            }
        },
        |message| {
            if let FromClient::Join { access, .. } = message {
                *access = Some(Access {
                    path: "/a".into(),
                    mode: "ro".into(),
                    inside: "/a".into(),
                });
            }
        },
    ];
    for change in changes {
        let client = world.client();
        let mut message = join();
        change(&mut message);
        say(&client, &message);
        world.turn();
        assert_eq!(refusal(&client), "differs");
    }
    // The same sandbox, but a disposable one: it says so, and nobody joins it.
    world.keeper.unit.once = true;
    let client = world.client();
    say(&client, &FromClient::Info {});
    world.turn();
    assert!(matches!(
        heard(&client),
        Some(FromKeeper::Info { once: true, .. })
    ));
    let client = world.client();
    say(&client, &join());
    world.turn();
    assert_eq!(refusal(&client), "differs");
    world.keeper.stop = Some(0);
    let client = world.client();
    say(&client, &join());
    world.turn();
    assert_eq!(refusal(&client), "busy");
    assert_eq!(heard::<ToSupervisor>(&world.inside), None);
}

#[test]
fn a_sandbox_without_a_display_refuses_a_window() {
    let mut world = World::new("window");
    // With a display nobody is refused.
    let client = world.client();
    say(&client, &windowed());
    world.turn();
    let start = heard(&world.inside);
    assert!(matches!(start, Some(ToSupervisor::Start { job: 1, .. })));

    let why = Error::new(Kind::Refused, "wayland_open", vec![("name", "n".into())]);
    world.keeper.no_window = Some(why.because("cause"));
    let client = world.client();
    say(&client, &windowed());
    world.turn();
    let Some(FromKeeper::Refused { note, exit }) = heard(&client) else {
        panic!("not refused");
    };
    assert_eq!((note.code.as_str(), exit), ("wayland_open", 125));
    assert_eq!(
        (note.args["name"].as_str(), note.args["detail"].as_str()),
        ("n", "cause")
    );
    assert_eq!(heard::<ToSupervisor>(&world.inside), None);
    assert_eq!((world.keeper.jobs.len(), world.keeper.stop), (1, None));

    let client = world.client();
    say(&client, &join());
    world.turn();
    let start = heard(&world.inside);
    assert!(matches!(start, Some(ToSupervisor::Start { job: 2, .. })));

    // Another sandbox, or an ending one, says so first.
    let mut other = windowed();
    if let FromClient::Join { engine, .. } = &mut other {
        *engine = "wine".into();
    }
    let client = world.client();
    say(&client, &other);
    world.turn();
    assert_eq!(refusal(&client), "differs");
    world.keeper.stop = Some(0);
    let client = world.client();
    say(&client, &windowed());
    world.turn();
    assert_eq!(refusal(&client), "busy");
}

#[test]
fn silent_and_too_many_clients_cannot_hold_the_keeper_up() {
    let mut world = World::new("silent");
    let program = world.running();
    let (silent, late) = (world.client(), world.client());
    for client in &mut world.keeper.clients[1..] {
        client.silent_until = Some(Instant::now());
    }
    // Said in time, but the keeper was not listening.
    say(&late, &FromClient::Info {});
    world.keeper.turn(&world.signals, LONG);
    world.keeper.turn(&world.signals, Duration::ZERO);
    assert!(hung_up(&silent));
    assert!(matches!(heard(&late), Some(FromKeeper::Info { .. })));
    assert_eq!(world.keeper.clients.len(), 2);
    assert!(
        world
            .keeper
            .clients
            .iter()
            .all(|c| c.silent_until.is_none())
    );
    let next = world.client();
    world.keeper.clients[2].silent_until = Some(Instant::now() + LOCK_STEP);
    // Not only when something else comes.
    world.keeper.turn(&world.signals, LONG);
    assert!(hung_up(&next));

    // This listener is always ready and `accept` fails on it.
    rustix::io::write(&world.quiet[0], b"x").unwrap();
    let begin = Instant::now();
    assert!(world.keeper.turn(&world.signals, Duration::ZERO));
    assert!(begin.elapsed() >= LOCK_STEP, "it spins");
    let _many: Vec<_> = (0..CLIENTS).map(|_| world.client()).collect();
    // Known clients take no room, or `stop` could not come in.
    assert!(world.keeper.turn(&world.signals, Duration::ZERO));
    for client in world.keeper.clients.iter_mut().rev().take(CLIENTS) {
        client.silent_until = Some(Instant::now() + SILENT);
    }
    assert!(!world.keeper.turn(&world.signals, Duration::ZERO));
    assert_eq!(world.keeper.clients.len(), CLIENTS + 2);
    assert!(!hung_up(&program));
}

#[test]
fn a_lost_network_is_told_once_and_to_later_joins() {
    for lives in [true, false] {
        let mut world = World::new(&format!("net-{lives}"));
        let mut stage = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = Pid::from_child(&stage);
        let pidfd = pidfd_open(pid, PidfdFlags::empty()).unwrap();
        world.keeper.sandbox.network = Some(Network::default());
        world.keeper.sandbox.stage = Some((pid, pidfd));
        let first = world.running();
        assert_eq!(heard::<FromKeeper>(&first), None);
        if !lives {
            stage.kill().unwrap();
            stage.wait().unwrap();
        }
        pidfd_send_signal(&world.process, Signal::KILL).unwrap();
        let mut fds = [PollFd::new(&world.process, PollFlags::IN)];
        assert_eq!(poll_until(&mut fds, Instant::now() + COPY), Ok(1));
        world.turn();
        let later = world.client();
        say(&later, &join());
        world.turn();
        for client in [&first, &later] {
            let warned = match heard(client) {
                Some(FromKeeper::Warning { note }) => {
                    assert_eq!(note.code, "net_lost");
                    assert_eq!(note.args["folder"], "/root/unit");
                    true
                }
                None => false,
                other => panic!("{other:?}"),
            };
            assert_eq!(warned, lives);
            assert_eq!(heard::<FromKeeper>(client), None);
        }
        let _ = stage.kill();
        stage.wait().unwrap();
    }
}
