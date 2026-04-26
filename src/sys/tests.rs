use super::*;
use std::io::Read;
use std::os::fd::AsFd;
use std::process::{ExitStatus, Stdio};
use std::time::Instant;

const CASE: &str = "CRCR_TEST_CASE";

fn action(signal: i32) -> libc::sighandler_t {
    // SAFETY: only writes into the zeroed record.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut action);
        action.sa_sigaction
    }
}

fn query_alarm() -> (libc::sighandler_t, bool) {
    // SAFETY: only writes into the zeroed record.
    unsafe {
        let mut timer: libc::itimerval = std::mem::zeroed();
        libc::getitimer(libc::ITIMER_REAL, &mut timer);
        let value = timer.it_value;
        (
            action(libc::SIGALRM),
            value.tv_sec != 0 || value.tv_usec != 0,
        )
    }
}

/// A `true` whose child does `step` before anything of ours.
fn with(step: fn()) -> Command {
    let mut command = Command::new("true");
    // SAFETY: the steps below only make system calls.
    unsafe {
        command.pre_exec(move || {
            step();
            Ok(())
        })
    };
    command
}

/// Not a test of its own: the body of the processes that other tests start.
#[test]
fn helper() {
    let Ok(case) = std::env::var(CASE) else {
        return;
    };
    // SAFETY (all calls here): they take numbers or an initialised set.
    let done = match case.as_str() {
        "stopped" => {
            // An inherited mask must not hold the limit off.
            let set = signal_set(&[libc::SIGALRM]).unwrap();
            unsafe { libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
            let mut command = with(|| unsafe {
                // It dies with the helper, so none stays stopped.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                libc::write(2, b"s".as_ptr().cast(), 1);
                libc::raise(libc::SIGSTOP);
            });
            let _ = spawn_within(&mut command, &[], Duration::from_millis(500));
            false
        }
        "sent" => {
            let mut command = with(|| {
                unsafe { libc::kill(libc::getppid(), libc::SIGALRM) };
                std::thread::sleep(Duration::from_millis(100));
            });
            spawn_within(&mut command, &[], Duration::from_secs(5)).is_ok()
        }
        "after" => ["true", "/no/such/program"].into_iter().all(|program| {
            unsafe { libc::signal(libc::SIGALRM, libc::SIG_IGN) };
            let started = spawn(&mut Command::new(program), &[]);
            started.is_ok() == (program == "true") && query_alarm() == (libc::SIG_DFL, false)
        }),
        "signals" => {
            unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
            unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
            let fd = signals(&[libc::SIGINT, libc::SIGHUP]).unwrap();
            // To this thread only: the main thread of libtest does not block them.
            unsafe { libc::raise(libc::SIGINT) };
            unsafe { libc::raise(libc::SIGHUP) };
            let got = [(); 2].map(|()| next_signal(fd.as_fd()).unwrap());
            assert_eq!(got, [Some(libc::SIGINT), None]);
            // Blocked signals arrive even when ignored, so the action is looked at too.
            assert_eq!(action(libc::SIGINT), libc::SIG_DFL);
            assert_eq!(action(libc::SIGHUP), libc::SIG_IGN);
            let mut empty_mask = Command::new("grep");
            empty_mask.args(["-qE", "^SigBlk:\\s0+$", "/proc/self/status"]);
            // Through `spawn`: std alone hands the mask on.
            spawn(&mut empty_mask, &[])
                .unwrap()
                .wait()
                .unwrap()
                .success()
        }
        // libtest runs this in a thread: the exec moves it to the process number, and stops.
        "traced" => {
            unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) };
            let _ = Command::new("true").exec();
            false
        }
        _ => false,
    };
    std::process::exit(if done { 0 } else { 3 });
}

fn run(case: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "sys::tests::helper", "--test-threads=1"])
        .env(CASE, case)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Calls `meanwhile` until the process ends; None, and it is killed, after 5 s.
fn end(mut child: Child, meanwhile: impl Fn(&Child)) -> Option<ExitStatus> {
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(5) {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        meanwhile(&child);
        std::thread::sleep(Duration::from_micros(50));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    None
}

fn code(status: Option<ExitStatus>) -> Option<i32> {
    status.expect("still running after 5 s").code()
}

#[test]
fn a_stopped_child_ends_the_process() {
    assert_eq!(code(end(run("stopped"), |_| {})), Some(1));
}

#[test]
fn a_flood_of_alarms_does_not_lift_the_limit() {
    let mut child = run("stopped");
    // Only once the handler is there.
    let mut mark = [0u8; 1];
    child.stderr.take().unwrap().read_exact(&mut mark).unwrap();
    let flood = |child: &Child| {
        // Not reaped yet, so the number is still its own.
        let pid = rustix::process::Pid::from_child(child);
        for _ in 0..100 {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::ALARM);
        }
    };
    assert_eq!(code(end(child, flood)), Some(1));
}

#[test]
fn a_sent_alarm_does_nothing() {
    assert_eq!(code(end(run("sent"), |_| {})), Some(0));
}

#[test]
fn ignored_signals_arrive_but_not_a_hangup_and_children_get_an_empty_mask() {
    assert_eq!(code(end(run("signals"), |_| {})), Some(0));
}

#[test]
fn a_start_leaves_no_timer_and_no_handler() {
    assert_eq!(code(end(run("after"), |_| {})), Some(0));
}

#[test]
fn networks_of_this_machine() {
    // SAFETY: null, or a whole address that outlives the call.
    unsafe {
        assert_eq!(ip(std::ptr::null()), None);
        let mut other: libc::sockaddr = std::mem::zeroed();
        other.sa_family = libc::AF_PACKET as _;
        assert_eq!(ip(&other), None);
        let mut ipv6: libc::sockaddr_in6 = std::mem::zeroed();
        ipv6.sin6_family = libc::AF_INET6 as _;
        ipv6.sin6_addr.s6_addr = Ipv6Addr::LOCALHOST.octets();
        let address = (&raw const ipv6).cast::<libc::sockaddr>();
        assert_eq!(ip(address), Some(Ipv6Addr::LOCALHOST.into()));
    }
    let found = networks().unwrap();
    // Not printed on failure: these are the real addresses of the machine.
    assert!(found.contains(&(Ipv4Addr::LOCALHOST.into(), 8)));
}

#[test]
fn the_peer_of_a_socket_is_this_user() {
    let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let own = rustix::process::geteuid().as_raw();
    assert_eq!(peer_uid(ours.as_fd()).unwrap(), own);
    let file = std::fs::File::open("/dev/null").unwrap();
    assert!(peer_uid(file.as_fd()).is_err());
}
