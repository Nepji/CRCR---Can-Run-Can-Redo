//! What must not wait, and what happens when one side is gone.
use super::*;

#[test]
fn t31_no_step_waits() {
    let copy = scratch("pasted");
    let program = "stty -echo; echo ready; seq 1 20000; cat > \"$F\"";
    let mut user = User::start(program, &[("F", copy.to_str().unwrap())]);
    user.sees("ready\r\n");
    let pasted = "0123456789abcdef0123456789abcde\n".repeat(3200) + "\x04";
    let mut sent = 0;
    let paste = |user: &User, sent: &mut usize| {
        if let Ok(n) = rustix::io::write(user.a(), &pasted.as_bytes()[*sent..]) {
            *sent += n;
        }
    };
    let since = Instant::now();
    while since.elapsed() < Duration::from_millis(500) {
        paste(&user, &mut sent);
        assert_eq!(user.ask('I'), format!("I Some({})", libc::SIGINT));
    }
    assert!(sent < pasted.len(), "nothing was ever full");
    user.said.clear();
    user.until("all through", |user| {
        if sent < pasted.len() {
            paste(user, &mut sent);
        }
        user.read();
        user.listen();
        user.said.contains("end\n")
    });
    let [_, slowest, _] = user.ends("Some(0)");
    assert!(slowest < 100, "{slowest} ms");
    assert!(std::fs::read(&*copy).unwrap() == pasted.as_bytes()[..pasted.len() - 1]);
    assert!(user.got == ("ready\r\n".to_string() + &numbers(20000)).as_bytes());
}

#[test]
fn t32_a_program_without_descriptors_costs_nothing() {
    let mut user = User::start("exec 0<&- 1>&- 2>&-; sleep 0.5; exit 5", &[]);
    let [rounds, ..] = user.ends("Some(5)");
    assert!(rounds < 50, "{rounds} rounds");
}

#[test]
fn t32_a_closed_terminal_does_not_stop_the_program() {
    for program in [
        "echo ready; sleep 0.3; seq 1 50000; exit 6",
        "echo ready; sleep 0.5; exit 6",
    ] {
        let mut user = User::start(program, &[]);
        user.sees("ready");
        user.a = None;
        let [rounds, ..] = user.ends("Some(6)");
        assert!(rounds < 50 || program.contains("seq"), "{rounds} rounds");
    }
}

#[test]
fn t32_a_paste_for_nobody_is_not_taken() {
    let closed = scratch("closed");
    let program = "exec 0<&- 1>&- 2>&-; : > \"$F\"; sleep 0.5; exit 5";
    let mut user = User::start(program, &[("F", closed.to_str().unwrap())]);
    user.until("closed", |_| closed.exists());
    let mut taken = 0;
    user.until("end", |user| {
        taken += rustix::io::write(user.a(), &[b'x'; 4096]).unwrap_or(0);
        user.listen();
        user.said.contains("end\n")
    });
    user.ends("Some(5)");
    // What the user's terminal and the client hold.
    assert!(taken < 100_000, "{taken} bytes");
}

/// Types lines until the program's terminal takes no more; how many bytes were they?
fn fill(a: &OwnedFd) -> usize {
    let line = b"0123456789abcdef0123456789abcde\n";
    let (mut taken, since) = (0, Instant::now());
    while since.elapsed() < Duration::from_millis(200) {
        match rustix::io::write(a, &line[taken % line.len()..]) {
            Ok(n) => taken += n,
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    taken
}

/// The other end and the program's, neither waits; no echo.
fn unread() -> (OwnedFd, OwnedFd) {
    let (a, theirs) = pair();
    let mut quiet = modes(&theirs);
    quiet.local_modes.remove(LocalModes::ECHO);
    termios::tcsetattr(&theirs, OptionalActions::Now, &quiet).unwrap();
    rustix::io::ioctl_fionbio(&theirs, true).unwrap();
    (a, theirs)
}

#[test]
fn t33_a_stop_is_lifted_with_a_full_queue() {
    limited(|| {
        let (a, theirs) = unread();
        rustix::io::write(&a, b"\x13").unwrap();
        while rustix::io::write(&theirs, b".").is_ok() {
            std::thread::sleep(Duration::from_millis(1));
        }
        fill(&a);
        assert_eq!(rustix::io::write(&theirs, b"x"), Err(Errno::AGAIN));
        end_input(a.as_fd(), &mut 2);
        assert_eq!(rustix::io::write(&theirs, b"x"), Ok(1));
    });
}

/// Reads the lines and both ends, calling `more` in between; then nothing may follow.
fn sees_the_end(theirs: &OwnedFd, taken: usize, mut more: impl FnMut()) {
    // The first one finishes a half line.
    let wanted = if taken % 32 == 0 { 2 } else { 1 };
    let (mut got, mut ends) = (0, 0);
    while ends < wanted {
        more();
        match rustix::io::read(theirs, &mut [0; 4096]) {
            Ok(0) => ends += 1,
            Ok(n) => got += n,
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    more();
    std::thread::sleep(Duration::from_millis(50));
    assert!(matches!(
        rustix::io::read(theirs, &mut [0; 9]),
        Err(Errno::AGAIN)
    ));
    assert_eq!(got, taken);
}

#[test]
fn t33_the_end_comes_after_a_full_queue_and_only_once() {
    limited(|| {
        let (a, theirs) = unread();
        let taken = fill(&a);
        let mut missing = 2;
        assert!(!end_input(a.as_fd(), &mut missing), "{taken} bytes");
        sees_the_end(&theirs, taken, || {
            end_input(a.as_fd(), &mut missing);
        });
        assert_eq!(missing, 0);
    });
}

#[test]
fn t33_the_client_ends_input_after_a_full_queue() {
    limited(|| {
        let (_a, theirs) = unread();
        let (given, mut io) = prepare([theirs.as_fd(); 3]).unwrap();
        rustix::io::ioctl_fionbio(&given.files[0], true).unwrap();
        let taken = fill(given.other_end.as_ref().unwrap());
        // As after a read from a closed window.
        io.terminal.as_mut().unwrap().input.as_mut().unwrap().from = None;
        io.step();
        sees_the_end(&given.files[0], taken, || {
            let mut fds = Vec::new();
            io.watch(&mut fds);
            let now = rustix::event::Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            if poll(&mut fds, Some(&now)).unwrap() > 0 {
                io.step();
            }
        });
    });
}

#[test]
fn t33_the_keeper_ends_input_and_lifts_a_stop() {
    let copy = scratch("ended");
    let settings = [("F", copy.to_str().unwrap()), ("CRCR_IO_KEEPER", "1")];
    for (keys, expected) in [("line\r", "line\n"), ("half", "half"), ("stop\x13", "stop")] {
        let mut user = User::start("cat > \"$F\"; exit 7", &settings);
        user.types(keys);
        user.tell('K');
        user.ends("Some(7)");
        let copied = std::fs::read_to_string(&*copy).unwrap();
        // A Ctrl+S that the kernel had not handled yet is an ordinary key once IXON is off.
        assert_eq!(copied.trim_end_matches('\x13'), expected);
    }
    let program = "echo ready; read x; seq 1 20000; exit 8";
    let mut user = User::start(program, &settings);
    user.sees("ready");
    user.types("\x13go\r");
    // It is blocked: nothing arrives.
    user.got.clear();
    std::thread::sleep(Duration::from_millis(100));
    user.read();
    assert!(user.got.is_empty());
    user.tell('K');
    user.ends("Some(8)");
}

#[test]
fn t34_the_terminal_controls_nobody() {
    let alive = scratch("alive");
    let program = "read -r stat < /proc/self/stat; echo \"$stat\"
        (sleep 0.3; echo still && echo alive > \"$F\") & exit 0";
    let settings = [
        ("F", alive.to_str().unwrap()),
        ("CRCR_IO_KEEPER", "1"),
        NO_TAKING,
    ];
    let mut user = User::start(program, &settings);
    user.ends("Some(0)");
    let stat = String::from_utf8(user.got.clone()).unwrap();
    let after_name = stat.rsplit(") ").next().unwrap();
    assert_eq!(after_name.split(' ').nth(4), Some("0"), "{stat}");
    assert!(alive.exists());
}

#[test]
fn t35_a_line_of_crcr_is_printed_with_the_old_settings() {
    let mut user = User::start("cat", &[]);
    assert_eq!(user.ask('B'), "B None");
    assert!(raw(user.a()));
    user.sees("beside\r\n");
}
