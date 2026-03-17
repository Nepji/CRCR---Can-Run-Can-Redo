use super::*;
use crate::launch::protocol::Checks;
use crate::names::encode_path;
use crate::store::identity::Identity;
use rustix::net::{AddressFamily, SocketFlags, socketpair};
use std::io::Read;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};

/// The supervisor as a child of the test.
struct Sup {
    child: Child,
    control: Option<OwnedFd>,
}

impl Drop for Sup {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn binary() -> PathBuf {
    let own = std::env::current_exe().unwrap();
    let mut found = own.ancestors().map(|folder| folder.join("crcr"));
    found
        .find(|path| path.is_file())
        .expect("target/debug/crcr")
}

fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("sup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Runs `line` in a shell with the control socket as standard input.
fn launch(line: &str, args: &[OsString]) -> Sup {
    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    let (ours, theirs) = socketpair(AddressFamily::UNIX, kind, flags, None).unwrap();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", line]).args(args).stdin(theirs);
    Sup {
        child: command.spawn().unwrap(),
        control: Some(ours),
    }
}

/// Without a sandbox; `before` is put in front of the `exec`.
fn raw_sup(before: &str) -> Sup {
    let line = format!(r#"{before} exec "$0" __inside 3 3<&0 </dev/null"#);
    launch(&line, &[binary().into()])
}

fn check(pins: &[String], masks: &[String]) -> ToSupervisor {
    ToSupervisor::Check {
        pins: pins.to_vec(),
        masks: masks.to_vec(),
    }
}

fn start(job: u32, argv: &[&str]) -> ToSupervisor {
    ToSupervisor::Start {
        job,
        argv: argv.iter().map(|arg| arg.to_string()).collect(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        cwd: "/".into(),
        helper: false,
        xwayland: None,
    }
}

fn sh(job: u32, script: &str) -> ToSupervisor {
    start(
        job,
        &[
            "/bin/sh",
            "-c",
            &script.replace('%', "%25").replace('\n', "%0A"),
        ],
    )
}

fn null() -> std::fs::File {
    std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .unwrap()
}

impl Sup {
    fn fd(&self) -> BorrowedFd<'_> {
        self.control.as_ref().unwrap().as_fd()
    }

    fn ready(before: &str) -> (Sup, Checks) {
        let mut sup = raw_sup(before);
        let checks = sup.check(&[], &[]);
        (sup, checks)
    }

    fn check(&mut self, pins: &[String], masks: &[String]) -> Checks {
        send(self.fd(), &check(pins, masks), &[]).unwrap();
        match self.next() {
            FromSupervisor::Ready { checks } => checks,
            other => panic!("not ready: {other:?}"),
        }
    }

    fn next(&mut self) -> FromSupervisor {
        let mut fds = [PollFd::new(self.control.as_ref().unwrap(), PollFlags::IN)];
        let limit = Timespec::try_from(Duration::from_secs(20)).unwrap();
        assert_eq!(poll(&mut fds, Some(&limit)), Ok(1), "no message in 20 s");
        let got = receive::<FromSupervisor>(self.fd(), MAX_MESSAGE).unwrap();
        got.expect("the supervisor closed the channel").0
    }

    fn expect(&mut self, msg: FromSupervisor) {
        assert_eq!(self.next(), msg);
    }

    /// Sends `start` with /dev/null as input and errors, `output` as output.
    fn start_to(&self, msg: &ToSupervisor, output: BorrowedFd<'_>) {
        let null = null();
        send(self.fd(), msg, &[null.as_fd(), output, null.as_fd()]).unwrap();
    }

    fn start(&self, msg: &ToSupervisor) {
        self.start_to(msg, null().as_fd());
    }

    /// Runs a program to its end and gives its output.
    fn output(&mut self, job: u32, msg: ToSupervisor) -> Vec<u8> {
        let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
        self.start_to(&msg, write.as_fd());
        drop(write);
        self.expect(FromSupervisor::Started { job });
        let mut out = Vec::new();
        std::fs::File::from(read).read_to_end(&mut out).unwrap();
        self.ended(job, Some(0), None);
        out
    }

    /// `exited` and then `idle`.
    fn ended(&mut self, job: u32, code: Option<i32>, signal: Option<i32>) {
        self.expect(FromSupervisor::Exited { job, code, signal });
        self.expect(FromSupervisor::Idle {});
    }

    fn end(mut self) -> Option<i32> {
        let since = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(since.elapsed() < Duration::from_secs(10), "still running");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn stop(&self, grace_ms: u32, argv: &[&str]) {
        let argv = argv.iter().map(|arg| arg.to_string()).collect();
        send(self.fd(), &ToSupervisor::Stop { grace_ms, argv }, &[]).unwrap();
    }
}

mod programs;
mod sandboxed;
