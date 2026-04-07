use super::*;
use rustix::event::{PollFlags, poll};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::pty::OpenptFlags;
use rustix::termios::{self, LocalModes, OptionalActions, Termios, Winsize};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod client;
mod settings;
mod waiting;
use client::User;

/// bash opens a terminal that is its descriptor 0 by name, and it then controls bash. In a sandbox
/// that name does not lead to it.
const NO_TAKING: (&str, &str) = ("CRCR_IO_INPUT", "/dev/null");
const LIMIT: Duration = Duration::from_secs(10);

/// The user's terminal: the test's end, never waiting, and the other one.
fn pair() -> (OwnedFd, OwnedFd) {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let a = rustix::pty::openpt(flags).unwrap();
    rustix::pty::unlockpt(&a).unwrap();
    let theirs = rustix::pty::ioctl_tiocgptpeer(&a, flags).unwrap();
    rustix::io::ioctl_fionbio(&a, true).unwrap();
    termios::tcsetwinsize(&a, size(31, 97)).unwrap();
    (a, theirs)
}

fn size(ws_row: u16, ws_col: u16) -> Winsize {
    Winsize {
        ws_row,
        ws_col,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn modes(terminal: impl AsFd) -> Termios {
    termios::tcgetattr(terminal).unwrap()
}

fn shown(terminal: impl AsFd) -> String {
    format!("{:?}", modes(terminal))
}

fn raw(terminal: impl AsFd) -> bool {
    let now = modes(terminal).local_modes;
    !now.intersects(LocalModes::ICANON | LocalModes::ECHO) && now.contains(LocalModes::ISIG)
}

/// A file of one test, gone with it.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/launch-io");
    std::fs::create_dir_all(&dir).unwrap();
    // The time too: a process number comes again, and the file of another run stays its own.
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    Scratch(dir.join(format!("{name}-{}-{now}", std::process::id())))
}

/// For what this process does itself: a wait fails instead of hanging.
fn limited(test: fn()) {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        test();
        tell.send(()).unwrap();
    });
    told.recv_timeout(LIMIT).expect("it failed or waits");
}

/// What `seq 1 LAST` prints through a terminal.
fn numbers(last: u32) -> String {
    (1..=last).map(|n| format!("{n}\r\n")).collect()
}

/// Reads without waiting until there is nothing now, or nobody who could write.
fn rest(from: &OwnedFd) -> (usize, Errno) {
    let (mut sum, mut bytes) = (0, [0; 4096]);
    loop {
        match rustix::io::read(from, &mut bytes) {
            Ok(n) => sum += n,
            Err(error) => return (sum, error),
        }
    }
}

#[test]
fn t20_folders_path_descriptors_and_main_sides_are_refused() {
    let (a, theirs) = pair();
    let before = shown(&theirs);
    let open = |path, flags| rustix::fs::open(path, flags, Mode::empty()).unwrap();
    let (ours, hung_up) = pair();
    drop(ours);
    // A child that another test is just starting holds a copy until its exec.
    for _ in 0..1000 {
        if termios::tcgetattr(&hung_up).is_ok() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let gone = Errno::IO.to_string();
    let cases = [
        (
            open("/", OFlags::RDONLY),
            "a folder cannot be handed to a program",
        ),
        (
            open("/", OFlags::PATH),
            "it is not open for reading or writing",
        ),
        (
            open("/dev/null", OFlags::PATH),
            "it is not open for reading or writing",
        ),
        (a, "it controls a terminal"),
        (hung_up, &gone),
    ];
    for (bad, reason) in &cases {
        for place in 0..3 {
            let mut from = [theirs.as_fd(); 3];
            from[place] = bad.as_fd();
            let error = prepare(from).err().expect(reason);
            assert_eq!(error.code, "io_failed");
            assert_eq!(error.args[0].1, format!("/dev/fd/{place}"));
            assert_eq!(error.args[1].1, *reason);
        }
    }
    assert_eq!(shown(&theirs), before);
}

#[test]
fn t21_nothing_written_before_the_end_is_lost() {
    let expected = numbers(5000) + "END";
    for round in 0..100 {
        let mut user = User::start("seq 1 5000; printf END", &[]);
        user.ends("Some(0)");
        assert!(user.got == expected.as_bytes(), "round {round}");
    }
}

#[test]
fn t21_nothing_is_lost_on_a_slow_terminal() {
    let mut user = User::start("seq 1 50000; printf END", &[]);
    user.until("slow", |user| {
        user.read();
        user.listen();
        std::thread::sleep(Duration::from_millis(2));
        user.said.contains("end\n")
    });
    user.ends("Some(0)");
    assert!(user.got == (numbers(50000) + "END").as_bytes());
}

#[test]
fn t22_the_kernel_holds_less_than_the_limit() {
    limited(fill);
}

fn fill() {
    for (chunk, byte) in [
        (1, b'x'),
        (100, b'x'),
        (4096, b'x'),
        (1, b'\n'),
        (100, b'\n'),
    ] {
        let (_a, theirs) = pair();
        let (given, _io) = prepare([theirs.as_fd(); 3]).unwrap();
        rustix::io::ioctl_fionbio(&given.files[1], true).unwrap();
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(300) {
            if rustix::io::write(&given.files[1], &vec![byte; chunk]).is_err() {
                // The kernel moves bytes between its two buffers a moment later.
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let other_end = given.other_end.unwrap();
        let (held, error) = rest(&other_end);
        println!("held by the kernel, {byte} by {chunk}: {held}");
        assert!(held > 0 && held < LAST);
        assert_eq!(error, Errno::AGAIN);
        rustix::io::ioctl_fionbio(&given.files[1], false).unwrap();
        rustix::io::write(&given.files[1], b"last").unwrap();
        drop(given.files);
        let (mut last, mut error) = rest(&other_end);
        // A child that another test is just starting holds a copy until its exec.
        while error == Errno::AGAIN {
            let more = rest(&other_end);
            (last, error) = (last + more.0, more.1);
        }
        assert_eq!((last, error), (4, Errno::IO));
    }
}

#[test]
fn t23_another_writer_does_not_hold_the_client_and_goes_on() {
    let marks = scratch("marks");
    let program = "(while echo x; do echo . >> \"$F\"; done; echo failed >> \"$F\") 2>/dev/null &
        yes & yes & yes & sleep 0.3; exit 3";
    let settings = [
        ("F", marks.to_str().unwrap()),
        ("CRCR_IO_KEEPER", "1"),
        NO_TAKING,
    ];
    let mut user = User::start(program, &settings);
    let [_, _, after] = user.ends("Some(3)");
    assert!(after < 1000, "{after} ms");
    assert!(user.said.contains("goes on true"), "{}", user.said);
    // Else its loop could make the file again.
    user.until("the writer's end", |_| {
        std::fs::read_to_string(&*marks).unwrap().contains("failed")
    });
}

#[test]
fn t27_keys_reach_the_program_once() {
    let mut user = User::start("cat", &[]);
    user.types("hello\r");
    user.sees("hello\r\nhello\r\n");
    user.presses("\x04");
    user.ends("Some(0)");
    assert_eq!(user.got, b"hello\r\nhello\r\n");

    let mut user = User::start("stty raw -echo; echo ready; head -c 2 | od -An -tx1", &[]);
    user.sees("ready");
    user.presses("\x13\x11");
    user.ends("Some(0)");
    user.sees("13 11");
}

#[test]
fn t28_the_size_is_copied() {
    let mut user = User::start("stty size; read x; stty size; read x; stty size", &[]);
    user.sees("31 97\r\n");
    assert_eq!(user.ask('C'), "C None");
    termios::tcsetwinsize(user.a(), size(40, 120)).unwrap();
    assert_eq!(user.ask('W'), format!("W Some({})", libc::SIGWINCH));
    user.types("\r");
    user.sees("40 120\r\n");
    termios::tcsetwinsize(user.a(), size(41, 121)).unwrap();
    assert_eq!(user.ask('C'), format!("C Some({})", libc::SIGWINCH));
    assert_eq!(user.ask('T'), "T None");
    assert_eq!(user.ask('I'), format!("I Some({})", libc::SIGINT));
    user.presses("\r");
    user.sees("41 121\r\n");
    user.ends("Some(0)");
}

#[test]
fn t29_a_file_arrives_whole_and_cannot_be_changed() {
    let (file, copy) = (scratch("file"), scratch("copy"));
    let bytes: Vec<u8> = (0..1u32 << 18).flat_map(u32::to_le_bytes).collect();
    std::fs::write(&*file, &bytes).unwrap();
    let settings = [
        ("CRCR_IO_INPUT", file.to_str().unwrap()),
        ("F", copy.to_str().unwrap()),
    ];
    let mut user = User::start("cat > \"$F\"; exit 4", &settings);
    user.ends("Some(4)");
    assert!(std::fs::read(&*copy).unwrap() == bytes);
    for program in [
        "cat > /dev/null; echo bad 1<>/proc/self/fd/0; : > /proc/self/fd/0; exit 4",
        "sleep 0.3; exit 4",
        "exec 0<&-; sleep 0.3; exit 4",
    ] {
        let mut user = User::start(program, &settings);
        assert_eq!(user.ask('N'), "N None");
        let [rounds, ..] = user.ends("Some(4)");
        assert!(rounds < 200, "{program}: {rounds} rounds");
    }
    assert!(std::fs::read(&*file).unwrap() == bytes);
}

#[test]
fn t30_only_terminals_and_an_input_file_are_replaced() {
    limited(mixes);
}

fn mixes() {
    let id = |fd: BorrowedFd<'_>| {
        let stat = rustix::fs::fstat(fd).unwrap();
        (stat.st_dev, stat.st_ino)
    };
    let path = scratch("mixed");
    std::fs::write(&*path, "0123456789").unwrap();
    let mut file = File::options().read(true).write(true).open(&*path).unwrap();
    file.read_exact(&mut [0; 4]).unwrap();
    let (_a, theirs) = pair();
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"waiting").unwrap();
    let (f, t, r, w) = (file.as_fd(), theirs.as_fd(), reader.as_fd(), writer.as_fd());
    for (from, replaced) in [
        ([t, f, t], [true, false, true]),
        ([f, t, t], [true; 3]),
        ([r, w, w], [false; 3]),
        ([t, w, w], [true, false, false]),
        ([r, w, t], [false, false, true]),
    ] {
        let (given, mut io) = prepare(from).unwrap();
        let mut terminals = Vec::new();
        for place in 0..3 {
            let now = given.files[place].as_fd();
            assert_eq!(id(now) != id(from[place]), replaced[place]);
            if termios::isatty(now) {
                terminals.push(id(now));
            }
        }
        terminals.dedup();
        assert!(terminals.len() <= 1);
        assert_eq!(given.other_end.is_some(), !terminals.is_empty());
        assert!(!io.done());
        io.step();
        if from[0].as_raw_fd() == f.as_raw_fd() {
            // From the present position, then the end.
            let mut text = String::new();
            io.step();
            let [input, ..] = given.files;
            File::from(input).read_to_string(&mut text).unwrap();
            assert_eq!(text, "456789");
        }
        io.ended();
        io.step();
        assert!(io.done());
    }
}
