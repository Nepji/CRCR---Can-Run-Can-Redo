//! A helper process that plays client, keeper and pid 1, and the user in front of it.
use super::*;
use rustix::process::{
    Pid, PidfdFlags, Signal, WaitOptions, pidfd_open, pidfd_send_signal, waitpid,
};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::time::Instant;

fn say(line: &str) {
    std::io::stderr()
        .write_all(format!("{line}\n").as_bytes())
        .unwrap();
}

/// The shell takes the terminal, as after `bg`.
fn background(a: &OwnedFd) {
    termios::tcsetpgrp(a, rustix::process::getsid(None).unwrap()).unwrap();
}

/// What a shell does for a job; without one the kernel ignores Ctrl+Z.
fn shell(a: &OwnedFd) {
    let mut job = Command::new(std::env::current_exe().unwrap());
    job.args(std::env::args_os().skip(1));
    #[allow(clippy::zombie_processes)] // `waitpid` below also tells of a stop
    let job = job.env("CRCR_IO_JOB", "1").process_group(0).spawn();
    let job = Pid::from_child(&job.unwrap());
    while let Some((_, status)) = waitpid(Some(job), WaitOptions::UNTRACED).unwrap() {
        if !status.stopped() {
            break;
        }
        if std::env::var_os("CRCR_IO_BG").is_some() {
            background(a);
            rustix::process::kill_process(job, Signal::CONT).unwrap();
        }
    }
}

fn letter(io: &mut Io, a: &OwnedFd, letter: u8) -> bool {
    let signal = match letter {
        b'W' => libc::SIGWINCH,
        b'Z' => libc::SIGTSTP,
        b'C' => libc::SIGCONT,
        b'T' => libc::SIGTTOU,
        b'I' => libc::SIGINT,
        b'N' => 0,
        b'E' | b'K' => return false,
        b'P' => panic!("asked for"),
        b'B' => {
            io.beside(|| rustix::io::write(a, b"beside\n").unwrap());
            0
        }
        // After a SIGSTOP from outside the shell sets the terminal for itself, then `bg`.
        b'F' => {
            background(a);
            let mut new = modes(a);
            new.local_modes |= LocalModes::ICANON | LocalModes::ECHO | LocalModes::ECHONL;
            termios::tcsetattr(a, OptionalActions::Now, &new).unwrap();
            libc::SIGCONT
        }
        _ => std::process::exit(9),
    };
    let answer = if signal == 0 { None } else { io.signal(signal) };
    say(&format!("{} {answer:?}", letter as char));
    true
}

// With the letter K the program outlives the client, and the keeper waits for it or not.
#[allow(clippy::zombie_processes)]
fn client(a: &OwnedFd, program: &str) {
    let first = match std::env::var("CRCR_IO_INPUT") {
        Ok(path) => std::fs::File::open(path).unwrap().into(),
        Err(_) => a.try_clone().unwrap(),
    };
    let second = match std::env::var("CRCR_IO_OUTPUT") {
        Ok(path) => File::create(path).unwrap().into(),
        Err(_) => a.try_clone().unwrap(),
    };
    let (given, mut io) = prepare([first.as_fd(), second.as_fd(), a.as_fd()]).unwrap();
    let [input, output, errors] = given.files;
    let mut command = Command::new("/bin/sh");
    command.args(["-c", program]).stdin(input);
    command.stdout(output).stderr(errors);
    let mut child = crate::sys::spawn(&mut command, &[]).unwrap();
    // It still holds the program's end.
    drop(command);
    // Before `enter` a SIGCONT must not start raw input.
    io.signal(libc::SIGCONT);
    assert!(modes(a).local_modes.contains(LocalModes::ICANON));
    if std::env::var_os("CRCR_IO_BACKGROUND").is_some() {
        background(a);
    }
    io.enter();
    say("entered");
    let exit = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    let letters = std::io::stdin();
    let (mut rounds, mut slowest, mut code) = (0, Duration::ZERO, None);
    let mut over = Instant::now();
    while !io.done() {
        let mut fds = vec![
            PollFd::new(&letters, PollFlags::IN),
            PollFd::new(&exit, PollFlags::IN),
        ];
        if code.is_some() {
            fds.pop();
        }
        io.watch(&mut fds);
        poll(&mut fds, None).unwrap();
        let asked = !fds[0].revents().is_empty();
        let exited = code.is_none() && !fds[1].revents().is_empty();
        rounds += 1;
        if asked {
            let mut byte = [0];
            rustix::io::read(&letters, &mut byte).unwrap();
            if !letter(&mut io, a, byte[0]) {
                break;
            }
        }
        if exited {
            code = child.wait().unwrap().code();
            over = Instant::now();
            io.ended();
        }
        let since = Instant::now();
        io.step();
        slowest = slowest.max(since.elapsed());
    }
    let (after, slowest) = (over.elapsed().as_millis(), slowest.as_millis());
    say(&format!("numbers {rounds} {slowest} {after}"));
    drop(io);
    if std::env::var_os("CRCR_IO_KEEPER").is_some() {
        code = keeper(given.other_end.unwrap(), &mut child, code);
    }
    say(&format!("code {code:?}"));
}

/// Reads for the program until it ends, or for a second if it has ended and another one writes.
fn keeper(other_end: OwnedFd, child: &mut Child, code: Option<i32>) -> Option<i32> {
    let marks = || std::fs::read_to_string(std::env::var("F").unwrap()).unwrap_or_default();
    let (before, since) = (marks(), Instant::now());
    let mut missing = 2;
    let mut ended = end_input(other_end.as_fd(), &mut missing);
    let limit = Duration::from_secs(if code.is_some() { 1 } else { 9 });
    while since.elapsed() < limit {
        let wanted = PollFlags::IN | PollFlags::OUT;
        let wanted = if ended { PollFlags::IN } else { wanted };
        let mut fds = [PollFd::new(&other_end, wanted)];
        let time = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 10_000_000,
        };
        poll(&mut fds, Some(&time)).unwrap();
        let now = fds[0].revents();
        if now.contains(PollFlags::OUT) {
            ended = end_input(other_end.as_fd(), &mut missing);
        }
        if now.intersects(PollFlags::IN | PollFlags::HUP) && !discard(other_end.as_fd()) {
            break;
        }
        if code.is_none()
            && let Some(status) = child.try_wait().unwrap()
        {
            return status.code();
        }
    }
    let now = marks();
    let goes_on = now.len() > before.len() && !now.contains("failed");
    say(&format!("goes on {goes_on}"));
    code.or_else(|| child.wait().unwrap().code())
}

/// Not a test of its own: the body of the processes that other tests start.
#[test]
fn helper() {
    let Ok(program) = std::env::var("CRCR_IO_PROGRAM") else {
        return;
    };
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let a = rustix::fs::open(std::env::var("CRCR_IO_A").unwrap(), flags, Mode::empty()).unwrap();
    if std::env::var_os("CRCR_IO_JOB").is_none() {
        rustix::process::setsid().unwrap();
        rustix::process::ioctl_tiocsctty(&a).unwrap();
        if std::env::var_os("CRCR_IO_LEADER").is_none() {
            shell(&a);
            std::process::exit(0);
        }
    }
    termios::tcsetpgrp(&a, rustix::process::getpgrp()).unwrap();
    say(&format!("pid {}", std::process::id()));
    let _ = catch_unwind(AssertUnwindSafe(|| client(&a, &program)));
    say("end");
    std::process::exit(0);
}

pub struct User {
    /// The shell, or the client itself.
    helper: Child,
    client: Option<(u32, OwnedFd)>,
    /// None: the user has closed the window.
    pub a: Option<(OwnedFd, OwnedFd)>,
    letters: ChildStdin,
    errors: ChildStderr,
    pub said: String,
    pub got: Vec<u8>,
}

impl User {
    pub fn start(program: &str, settings: &[(&str, &str)]) -> User {
        let (a, theirs) = pair();
        User::at(a, theirs, program, settings)
    }

    pub fn at(a: OwnedFd, theirs: OwnedFd, program: &str, settings: &[(&str, &str)]) -> User {
        let path = termios::ttyname(&theirs, Vec::new()).unwrap();
        // The real client blocks both. An ignored SIGTTOU too lets the background change settings.
        let mut helper = Command::new("/bin/sh");
        helper.args(["-c", "trap '' HUP TTOU; exec \"$@\"", "sh"]);
        helper.arg(std::env::current_exe().unwrap());
        helper.args(["--exact", "launch::io::tests::client::helper"]);
        helper.args(["--test-threads=1", "--nocapture"]);
        helper.env("CRCR_IO_PROGRAM", program);
        helper.env("CRCR_IO_A", path.to_str().unwrap());
        helper.envs(settings.iter().copied());
        helper.stdin(Stdio::piped()).stdout(Stdio::null());
        let mut helper = helper.stderr(Stdio::piped()).spawn().unwrap();
        let errors = helper.stderr.take().unwrap();
        rustix::io::ioctl_fionbio(&errors, true).unwrap();
        let mut user = User {
            letters: helper.stdin.take().unwrap(),
            helper,
            client: None,
            a: Some((a, theirs)),
            errors,
            said: String::new(),
            got: Vec::new(),
        };
        user.hears("entered\n");
        let pid = user.said.lines().find_map(|line| line.strip_prefix("pid "));
        let pid = pid.unwrap().parse().unwrap();
        let file = pidfd_open(Pid::from_raw(pid as i32).unwrap(), PidfdFlags::empty());
        // None: it has ended already.
        user.client = file.ok().map(|file| (pid, file));
        user
    }

    pub fn a(&self) -> &OwnedFd {
        &self.a.as_ref().unwrap().0
    }

    /// Only the reports of the helper; the terminal is not read.
    pub fn listen(&mut self) {
        let mut text = [0; 4096];
        if let Ok(n) = self.errors.read(&mut text) {
            self.said += &String::from_utf8_lossy(&text[..n]);
        }
    }

    pub fn read(&mut self) {
        let mut bytes = [0; 4096];
        if let Some((a, _)) = &self.a
            && let Ok(n) = rustix::io::read(a, &mut bytes)
        {
            self.got.extend(&bytes[..n]);
        }
    }

    pub fn until(&mut self, what: &str, mut there: impl FnMut(&mut User) -> bool) {
        let since = Instant::now();
        while !there(self) {
            assert!(
                since.elapsed() < LIMIT,
                "{what}: {:?}, {} bytes, last {:?}",
                self.said,
                self.got.len(),
                String::from_utf8_lossy(&self.got[self.got.len().saturating_sub(200)..])
            );
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    pub fn hears(&mut self, words: &str) {
        self.until(words, |user| {
            user.listen();
            user.read();
            user.said.contains(words)
        });
    }

    pub fn sees(&mut self, words: &str) {
        self.until(words, |user| {
            user.listen();
            user.read();
            String::from_utf8_lossy(&user.got).contains(words)
        });
    }

    /// Sends a letter and returns the answer; the terminal is not read meanwhile.
    pub fn ask(&mut self, letter: char) -> String {
        self.said.clear();
        self.tell(letter);
        self.until("answer", |user| {
            user.listen();
            user.said.ends_with('\n')
        });
        assert!(self.said.starts_with(letter), "{}", self.said);
        self.said.trim().into()
    }

    pub fn tell(&mut self, letter: char) {
        self.letters.write_all(&[letter as u8]).unwrap();
    }

    pub fn presses(&mut self, keys: &str) {
        assert_eq!(rustix::io::write(self.a(), keys.as_bytes()), Ok(keys.len()));
    }

    /// Only for a program that goes on afterwards.
    pub fn types(&mut self, keys: &str) {
        self.presses(keys);
        // After the second answer a whole step lies behind the keys.
        self.ask('N');
        self.ask('N');
    }

    pub fn stopped(&mut self) {
        let path = format!("/proc/{}/stat", self.client.as_ref().unwrap().0);
        self.until("stopped", |_| {
            let stat = std::fs::read_to_string(&path).unwrap();
            stat.rsplit(')').next().unwrap().starts_with(" T")
        });
    }

    pub fn wakes(&self) {
        pidfd_send_signal(&self.client.as_ref().unwrap().1, Signal::CONT).unwrap();
    }

    /// Reads everything up to the end of the helper: rounds, slowest step, time after the end.
    pub fn ends(&mut self, code: &str) -> [u64; 3] {
        self.hears("end\n");
        // One more look: nothing can come any more.
        for _ in 0..8 {
            self.read();
        }
        assert!(
            self.said.contains(&format!("code {code}\n")),
            "{}",
            self.said
        );
        let line = self
            .said
            .lines()
            .find_map(|line| line.strip_prefix("numbers "));
        let mut numbers = line.unwrap().split(' ').map(|n| n.parse().unwrap());
        [(); 3].map(|()| numbers.next().unwrap())
    }
}

impl Drop for User {
    fn drop(&mut self) {
        // Then its shell ends by itself.
        let _ = match &self.client {
            Some((_, client)) => pidfd_send_signal(client, Signal::KILL).is_ok(),
            None => self.helper.kill().is_ok(),
        };
        let _ = self.helper.wait();
    }
}
