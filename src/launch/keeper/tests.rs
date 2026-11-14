use super::chain::tests::channel;
use super::*;
use crate::launch::plan::tests::drive_c::{mark, planned_on_c};
use crate::policy::forbidden::tests::Tmp;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;

fn binary() -> PathBuf {
    let own = std::env::current_exe().unwrap();
    let mut found = own.ancestors().map(|folder| folder.join("crcr"));
    found
        .find(|path| path.is_file())
        .expect("target/debug/crcr")
}

/// A home, a configuration and a runtime folder of its own, with the sandbox `home/Box`.
/// One at a time in this process.
struct World(PathBuf, #[expect(dead_code)] MutexGuard<'static, ()>);

static ONE: Mutex<()> = Mutex::new(());

impl World {
    fn new(name: &str) -> World {
        let alone = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("keeper-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for folder in ["home/Box", "home/Docs", "config", "run"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        fs::set_permissions(base.join("run"), Permissions::from_mode(0o700)).unwrap();
        let world = World(base, alone);
        world.crcr(&["init", "@home/Box"]);
        world
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(binary());
        command
            .env_clear()
            .env("HOME", self.at("home"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("XDG_RUNTIME_DIR", self.at("run"))
            .env("CRCR_LANG", "en");
        command
    }

    /// Arguments that start with `@` are paths below the test folder.
    fn crcr(&self, args: &[&str]) {
        let mut command = self.command();
        for arg in args {
            match arg.strip_prefix('@') {
                Some(path) => command.arg(self.at(path)),
                None => command.arg(arg),
            };
        }
        let done = command.output().unwrap();
        let text = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{args:?}: {text}");
    }

    fn program(&self, path: &str) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The runtime folder of the root; `init` has made it.
    fn runtime(&self) -> PathBuf {
        let root = self.at("home/Box").metadata().unwrap();
        self.at(&format!("run/crcr/{:x}-{:x}", root.dev(), root.ino()))
    }

    fn start(&self, file: &Path) -> OwnedFd {
        self.start_with(self.command(), file)
    }

    fn start_with(&self, keeper: Command, file: &Path) -> OwnedFd {
        self.hand(keeper, file, None)
    }

    fn hand(&self, keeper: Command, file: &Path, expect: Option<String>) -> OwnedFd {
        let runtime = File::open(self.runtime()).unwrap();
        let lock = lock::lock(runtime.as_fd()).unwrap();
        let request = Request {
            file: file.into(),
            on_c: None,
            args: vec![],
            engine: None,
            once: false,
            viewer: false,
            expect,
        };
        let null = File::open("/dev/null").unwrap();
        hand_over(keeper, &request, &[null.as_fd(); 3], lock).unwrap()
    }

    /// A keeper killed while it writes the record leaves the temporary file; nobody ever reads it.
    fn drop_half_written_records(&self) {
        for unit in self.runtime().read_dir().unwrap().flatten() {
            for file in unit.path().read_dir().into_iter().flatten().flatten() {
                if file.file_name().to_string_lossy().starts_with(".pid1.") {
                    fs::remove_file(file.path()).unwrap();
                }
            }
        }
    }

    /// Nothing is left: no process, no socket, no record, no lock.
    #[track_caller]
    fn clean(&self) {
        self.gone(Duration::from_secs(2));
        self.unlocked();
        let runtime = self.runtime();
        for unit in runtime.read_dir().unwrap() {
            let unit = unit.unwrap().path();
            if unit.is_dir() {
                assert_eq!(unit.read_dir().unwrap().count(), 0, "{unit:?}");
            }
        }
    }

    #[track_caller]
    fn unlocked(&self) {
        let dir = File::open(self.runtime()).unwrap();
        let running = lock::running(dir.as_fd(), Hold::Exclusive).unwrap();
        assert!(running.is_some(), "`running` is held");
        lock::take(dir.as_fd(), "lock", Duration::ZERO).unwrap();
    }

    /// Every process of a launch: keeper, stage, `bwrap` and pid 1. Only a keeper shows whose it is,
    /// so the others count for every world: a real run elsewhere fails this one, but nothing is missed.
    fn processes(&self) -> Vec<(i32, String)> {
        let mark = self.0.to_str().unwrap();
        let all = Path::new("/proc").read_dir().unwrap().flatten();
        all.filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let read = |name: &str| {
                let text = fs::read(entry.path().join(name)).ok()?;
                Some(String::from_utf8_lossy(&text).into_owned())
            };
            let line = read("cmdline")?;
            let has = |word| line.split('\0').any(|arg| arg == word);
            let ours = has("__stage")
                || has("__inside")
                || has("__keeper") && read("environ").is_none_or(|all| all.contains(mark));
            ours.then_some((pid, line))
        })
        .collect()
    }

    #[track_caller]
    fn gone(&self, limit: Duration) {
        let until = Instant::now() + limit;
        while !self.processes().is_empty() {
            assert!(Instant::now() < until, "left: {:?}", self.processes());
            sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[track_caller]
fn answer(channel: &OwnedFd) -> FromKeeper {
    let mut fds = [PollFd::new(channel, PollFlags::IN)];
    let until = Instant::now() + Duration::from_secs(40);
    assert_eq!(poll_until(&mut fds, until), Ok(1), "no answer");
    let (message, files) = receive(channel.as_fd(), MAX_PACKET).unwrap().expect("end");
    assert!(files.is_empty());
    message
}

/// The program started, ended well, and the sandbox with it.
#[track_caller]
fn ran(channel: &OwnedFd) {
    let mut seen = vec![];
    while seen.last() != Some(&FromKeeper::Stopped {}) {
        let answer = answer(channel);
        assert!(!matches!(answer, FromKeeper::Refused { .. }), "{answer:?}");
        if !matches!(answer, FromKeeper::Warning { .. }) {
            seen.push(answer);
        }
    }
    let ended = FromKeeper::Exited {
        code: Some(0),
        signal: None,
        hints: vec![],
    };
    let started = FromKeeper::Started { joined: false };
    assert_eq!(seen, [started, ended, FromKeeper::Stopped {}]);
}

#[test]
fn a_world_sees_only_its_own_processes() {
    let world = World::new("own");
    let start = |mut command: Command| {
        let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
        let (ours, theirs) = socketpair(AddressFamily::UNIX, kind, flags, None).unwrap();
        let child = command.arg("__keeper").stdin(theirs).spawn().unwrap();
        (ours, child)
    };
    let (channel, mut own) = start(world.command());
    // Its sweep must not reach the user's data folder, and it must not carry this world's mark.
    let mut foreign = Command::new(binary());
    foreign.env_clear().env("HOME", "/nonexistent");
    let (other_channel, mut other) = start(foreign);
    let seen: Vec<i32> = world.processes().iter().map(|(pid, _)| *pid).collect();
    // Both end with their channel.
    drop((channel, other_channel));
    let (id, _) = (
        own.id() as i32,
        (own.wait().unwrap(), other.wait().unwrap()),
    );
    assert!(
        seen.contains(&id) && !seen.contains(&(other.id() as i32)),
        "{seen:?}"
    );
}

/// By another process: a file that this one writes is busy while another thread starts something.
fn copy_sleep(to: &Path) {
    let done = Command::new("cp").arg("/bin/sleep").arg(to).status();
    assert!(done.unwrap().success());
}

#[test]
fn a_replaced_binary_is_refused() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("own-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let copy = base.join("copy");
    copy_sleep(&copy);
    let mut child = Command::new(&copy).arg("60").spawn().unwrap();
    let exe = PathBuf::from(format!("/proc/{}/exe", child.id()));
    assert_eq!(still_there(&exe).unwrap(), copy);
    fs::rename(&copy, base.join("old")).unwrap();
    copy_sleep(&copy);
    // The link follows a rename, so the old name is asked for after a deletion.
    fs::remove_file(base.join("old")).unwrap();
    let deleted = still_there(&exe).unwrap_err();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(deleted.code, "io_failed");
    assert!(deleted.args.contains(&("reason", "it was replaced".into())));
    // Another file under exactly the name that the link shows.
    let mut child = Command::new(&copy).arg("60").spawn().unwrap();
    let exe = PathBuf::from(format!("/proc/{}/exe", child.id()));
    fs::remove_file(&copy).unwrap();
    copy_sleep(&base.join("copy (deleted)"));
    let swapped = still_there(&exe).map_err(|error| error.code);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(swapped, Err("io_failed"));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn every_kind_of_unit_is_built_and_ends() {
    let world = World::new("kinds");
    let files = [
        "run.sh",
        "pub/deep/run.sh",
        "flag/run.sh",
        "flag/own/run.sh",
        "hid/run.sh",
    ]
    .map(|file| world.program(&format!("home/Box/{file}")));
    world.crcr(&["tag", "@home/Box/pub/deep", "no-net"]);
    world.crcr(&["allow", "@home/Box/flag", "@home/Docs", "--rw"]);
    world.crcr(&["tag", "@home/Box/flag/own", "no-net"]);
    world.crcr(&["tag", "@home/Box/hid", "no-share"]);
    for file in &files {
        let begin = Instant::now();
        let channel = world.start(file);
        ran(&channel);
        println!("{file:?}: after {:?}", begin.elapsed());
        world.clean();
    }
}

#[test]
fn a_handover_keeps_the_path_on_drive_c_and_an_absolute_folder() {
    let tmp = Tmp::new("launch-plan", "c-handover");
    mark(&tmp, 2);
    let on_c = b"C:\\x y\\100%\xff.exe";
    let plan = planned_on_c(&tmp, "a", on_c).unwrap();
    let (ours, theirs) = channel();
    let null = File::open("/dev/null").unwrap();
    let message = message(&plan.request);
    assert!(message.file.starts_with('/'), "{message:?}");
    send(ours.as_fd(), &message, &[null.as_fd(); 4]).unwrap();
    let (_open, signals) = channel();
    let cancel = Cancel {
        client: theirs.as_fd(),
        signals: signals.as_fd(),
    };
    let (request, files, _) = handover(&cancel).unwrap();
    assert_eq!(request.file, tmp.at("Games/a"));
    assert_eq!(request.on_c.unwrap().as_bytes(), on_c);
    assert_eq!(files.len(), 3);
}

mod old_bwrap;
mod real;

/// Refused before anything is built, so no real sandbox is needed.
#[test]
fn a_disposable_run_holds_running_alone() {
    let world = World::new("once-running");
    let file = world.program("home/Box/run.sh");
    let runtime = File::open(world.runtime()).unwrap();
    for (held, once) in [
        (Hold::Shared, true),
        (Hold::Exclusive, false),
        (Hold::Exclusive, true),
    ] {
        let running = lock::running(runtime.as_fd(), held).unwrap().unwrap();
        let lock = lock::lock(runtime.as_fd()).unwrap();
        let request = Request {
            file: file.clone(),
            on_c: None,
            args: vec![],
            engine: None,
            once,
            viewer: false,
            expect: None,
        };
        let null = File::open("/dev/null").unwrap();
        let channel = hand_over(world.command(), &request, &[null.as_fd(); 3], lock).unwrap();
        match answer(&channel) {
            FromKeeper::Refused { note, .. } => assert_eq!(note.code, "busy", "{once}"),
            other => panic!("{once}: {other:?}"),
        }
        // Not only closed: a process that another test starts may hold a copy until its `exec`.
        flock(&running.file, FlockOperation::Unlock).unwrap();
    }
}

#[test]
fn the_longest_request_fits_one_packet() {
    use crate::launch::plan::tests::{NO, engine, games, grant, planned};
    use crate::store::grants::Mode;
    // PATH_MAX without its NUL; no byte is UTF-8, so each takes three characters.
    let long = || {
        let mut path = b"/r".to_vec();
        while path.len() < 4095 {
            let name = (4095 - path.len() - 1).min(255);
            path.push(b'/');
            path.resize(path.len() + name, 0xFF);
        }
        PathBuf::from(OsString::from_vec(path))
    };
    let tmp = Tmp::new("keeper", "packet");
    let root = games(&tmp, &[(".", NO)]);
    let access = grant(&root, 1, &long(), Mode::Rw);
    let installed = engine(crate::engines::Engine::Native, "");
    let mut plan = planned(root, ".", &[access], installed);
    plan.request.file = long();
    plan.request.expect = Some(plan.expect());

    let flags = SocketFlags::CLOEXEC;
    let pair = socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, flags, None);
    let (ours, theirs) = pair.unwrap();
    send(ours.as_fd(), &message(&plan.request), &[]).unwrap();
    let got = receive::<Handover>(theirs.as_fd(), MAX_PACKET).unwrap();
    assert_eq!(got.unwrap().0.expect, plan.request.expect);
}
