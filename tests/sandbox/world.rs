//! One made-up user with the sandbox `home/Box`, and the processes that belong to it.
use rustix::fs::{CWD, FileType, FlockOperation, Mode, flock, mknodat};
use rustix::process::{Pid, Signal, kill_process};
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

mod compositor;
mod launch;
mod processes;
pub use compositor::{Compositor, reach};
pub use launch::{Launch, Run};
pub use processes::{below, children, kill, one_sandbox_at_most, until, xwaylands};
use processes::{proc, processes};

pub const PROBE: &str = include_str!("probes/probe.py");
pub const X11: &str = include_str!("probes/x11.py");
const PYTHON: &str = "/usr/bin/python3";
/// The longest that `crcr` itself may take: 20 s for a lock, 40 s for a start.
const LONGEST: u64 = 65;

/// Folders are reached by `@`: `@home/Box/run` is a path of this world.
pub struct World {
    pub base: PathBuf,
    pub binary: PathBuf,
    count: AtomicU32,
}

impl World {
    pub fn new(name: &str) -> World {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("run-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for folder in ["home/Box", "home/Docs", "config", "run", "said"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        fs::set_permissions(base.join("run"), Permissions::from_mode(0o700)).unwrap();
        let world = World {
            base,
            binary: env!("CARGO_BIN_EXE_crcr").into(),
            count: AtomicU32::new(0),
        };
        world.ok(&["init", "@home/Box"]);
        world
    }

    pub fn at(&self, path: &str) -> PathBuf {
        self.base.join(path)
    }

    pub fn exists(&self, path: &str) -> bool {
        self.at(path).exists()
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    pub fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn program(&self, path: &str, text: &str) -> PathBuf {
        let path = self.write(path, text);
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub fn shell(&self, path: &str, text: &str) -> PathBuf {
        self.program(path, &format!("#!/bin/sh\n{text}\n"))
    }

    /// `read _ < gate` in a program waits until `open_gate`.
    pub fn gate(&self, path: &str) {
        let mode = Mode::RUSR | Mode::WUSR;
        mknodat(CWD, self.at(path), FileType::Fifo, mode, 0).unwrap();
    }

    /// Waits for the reader first. With a line: `read` ends with 1 at an empty end.
    #[track_caller]
    pub fn open_gate(&self, path: &str) {
        use std::os::unix::fs::OpenOptionsExt;
        let mut gate = File::options();
        gate.write(true).custom_flags(libc::O_NONBLOCK);
        until(LONGEST, "a program that waits at the gate", || {
            gate.open(self.at(path))
                .is_ok_and(|mut gate| gate.write_all(b"\n").is_ok())
        });
    }

    pub fn command(&self, program: impl AsRef<OsStr>, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.at("home"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("XDG_RUNTIME_DIR", self.at("run"))
            .env("CRCR_LANG", "en")
            .env("TERM", "xterm")
            .env("PATH", "/usr/bin")
            .stdin(Stdio::null());
        for arg in args {
            match arg.strip_prefix('@') {
                Some(path) => command.arg(self.at(path)),
                None => command.arg(arg),
            };
        }
        command
    }

    pub fn crcr(&self, args: &[&str]) -> Command {
        self.command(&self.binary, args)
    }

    /// The output goes to files: a program that outlives its client would keep a pipe open.
    pub fn start(&self, mut command: Command) -> Launch {
        let number = self.count.fetch_add(1, Ordering::Relaxed);
        let [out, err] = ["out", "err"].map(|kind| self.at(&format!("said/{number}.{kind}")));
        command.stdout(File::create(&out).unwrap());
        command.stderr(File::create(&err).unwrap());
        let child = command.spawn();
        let child = child.unwrap_or_else(|error| panic!("{command:?}: {error}"));
        Launch { child, out, err }
    }

    /// All three descriptors are the terminal that is the input of `command`.
    pub fn start_on_terminal(&self, theirs: OwnedFd, mut command: Command) -> Launch {
        command.stdout(theirs.try_clone().unwrap());
        command.stderr(theirs.try_clone().unwrap()).stdin(theirs);
        let nowhere = PathBuf::from("/dev/null");
        Launch {
            child: command.spawn().unwrap(),
            out: nowhere.clone(),
            err: nowhere,
        }
    }

    #[track_caller]
    pub fn run(&self, args: &[&str]) -> Run {
        self.start(self.crcr(args)).finish()
    }

    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> Run {
        let run = self.run(args);
        assert_eq!(run.code(), 0, "{args:?}: {}{}", run.out, run.err);
        run
    }

    #[track_caller]
    pub fn answers(&self, command: Command, ops: &[&str]) -> Vec<String> {
        let run = self.start(command).finish();
        assert_eq!(run.code(), 0, "{ops:?}: {}{}", run.out, run.err);
        let lines: Vec<String> = run.out.lines().map(String::from).collect();
        assert_eq!(lines.len(), ops.len(), "{ops:?}: {}{}", run.out, run.err);
        lines
    }

    /// A program that says it runs in `up` and then waits: for `open_gate("home/Box/gate")` or its end.
    #[track_caller]
    pub fn hold(&self) -> Launch {
        if !self.exists("home/Box/gate") {
            self.gate("home/Box/gate");
            self.shell("home/Box/hold", "echo > up; read _ < gate");
        }
        let _ = fs::remove_file(self.at("home/Box/up"));
        let mut holder = self.start(self.crcr(&["run", "@home/Box/hold"]));
        holder.until("the first program", || self.exists("home/Box/up"));
        holder
    }

    /// What `probes/probe.py` answers as the program `path` of a sandbox.
    #[track_caller]
    pub fn probe(&self, path: &str, ops: &[&str]) -> Vec<String> {
        let mut command = self.crcr(&["run", &format!("@{path}"), "--"]);
        command.args(ops);
        self.answers(command, ops)
    }

    /// The same without any protection. Here `@` in the middle stands for this world: `read::@home/x`.
    #[track_caller]
    pub fn on_host(&self, ops: &[&str]) -> Vec<String> {
        let mut command = self.command(PYTHON, &["-c", PROBE]);
        let base = format!("::{}/", self.base.display());
        command.args(ops.iter().map(|op| op.replace("::@", &base)));
        self.answers(command, ops)
    }

    fn runtime(&self) -> PathBuf {
        let root = self.at("home/Box").metadata().unwrap();
        self.at(&format!("run/crcr/{:x}-{:x}", root.dev(), root.ino()))
    }

    /// Files in the runtime folders of the units: sockets and records.
    pub fn sockets(&self) -> Vec<PathBuf> {
        let units = self.runtime().read_dir().into_iter().flatten().flatten();
        let units = units.filter(|unit| unit.path().is_dir());
        let files = units.flat_map(|unit| unit.path().read_dir().into_iter().flatten().flatten());
        files.map(|file| file.path()).collect()
    }

    fn keepers(&self) -> Vec<i32> {
        let mark = self.base.to_str().unwrap();
        let mut all = processes();
        all.retain(|(pid, args)| {
            args.iter().any(|arg| arg == "__keeper")
                && proc(*pid, "environ").is_some_and(|all| all.contains(mark))
        });
        all.into_iter().map(|(pid, _)| pid).collect()
    }

    #[track_caller]
    pub fn keeper(&self) -> i32 {
        let all = self.keepers();
        assert_eq!(all.len(), 1, "keepers: {all:?}");
        all[0]
    }

    /// None: the sandbox was started without a network.
    #[track_caller]
    pub fn pasta(&self) -> Option<i32> {
        let child = only_child(self.keeper());
        let line = proc(child, "cmdline").unwrap();
        line.contains("__stage").then_some(child)
    }

    #[track_caller]
    pub fn bwrap(&self) -> i32 {
        let bwrap = only_child(self.pasta().unwrap_or_else(|| self.keeper()));
        let line = proc(bwrap, "cmdline").unwrap();
        assert!(line.contains("bwrap") && line.contains("__inside"));
        bwrap
    }

    /// No keeper, stage, `bwrap`, process 1 or program is left. All but keepers count for every world:
    /// a real run elsewhere fails this one, but nothing is missed.
    #[track_caller]
    pub fn gone(&self, seconds: u64) {
        let end = Instant::now() + Duration::from_secs(seconds);
        let left = |arg: &String| {
            ["__stage", "__inside"].contains(&arg.as_str()) || arg.starts_with("/sandbox/")
        };
        loop {
            let mut all = processes();
            all.retain(|(_, args)| args.iter().any(left));
            let keepers = self.keepers();
            if all.is_empty() && keepers.is_empty() {
                return;
            }
            let late = Instant::now() >= end;
            assert!(!late, "after {seconds} s: keepers {keepers:?}, {all:?}");
            sleep(Duration::from_millis(2));
        }
    }

    /// Nothing is left: no process, no socket, no record, no lock.
    #[track_caller]
    pub fn clean(&self) {
        self.gone(10);
        let left = self.sockets();
        assert!(left.is_empty(), "{left:?}");
        for name in ["lock", "running"] {
            let file = File::open(self.runtime().join(name)).unwrap();
            let free = flock(&file, FlockOperation::NonBlockingLockExclusive);
            assert_eq!(free, Ok(()), "`{name}` is held");
        }
    }
}

#[track_caller]
fn only_child(pid: i32) -> i32 {
    let all = children(pid);
    assert_eq!(all.len(), 1, "children of {pid}: {all:?}");
    all[0]
}

impl Drop for World {
    fn drop(&mut self) {
        for keeper in self.keepers() {
            let all = [vec![keeper], below(keeper)].concat();
            for pid in all.into_iter().filter_map(Pid::from_raw) {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
        // `CRCR_KEEP=1` leaves the folder, with its Wine prefixes, for a look.
        if !std::thread::panicking() && std::env::var_os("CRCR_KEEP").is_none() {
            fs::remove_dir_all(&self.base).unwrap();
        }
    }
}
