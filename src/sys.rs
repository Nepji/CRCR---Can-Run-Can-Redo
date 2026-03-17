//! The only file with unsafe code. Owner by round: ADR 3.15.
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::Duration;

/// ADR 3.5.
const START_LIMIT: Duration = Duration::from_secs(10);

/// Takes over an inherited descriptor and closes it for child programs.
pub fn take_fd(fd: i32) -> io::Result<OwnedFd> {
    if fd < 3 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: fcntl reads no memory of ours; it fails on a closed descriptor.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor is open, and `main` calls this once, before anything else opens one.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

fn close_range(first: u32, last: u32, flags: u32) -> io::Result<()> {
    // SAFETY: takes numbers only; callers answer for who still uses the descriptors.
    let result = unsafe { libc::syscall(libc::SYS_close_range, first, last, flags) };
    check(result as libc::c_int).map(drop)
}

/// Closes every descriptor from 3 up except `keep`. Only at the start, before anything owns another.
pub fn close_others(keep: BorrowedFd<'_>) -> io::Result<()> {
    let keep = keep.as_raw_fd() as u32;
    if keep > 3 {
        close_range(3, keep - 1, 0)?;
    }
    close_range(keep.max(2) + 1, u32::MAX, 0)
}

fn signal_set(signal: Option<libc::c_int>) -> io::Result<libc::sigset_t> {
    // SAFETY: a zeroed set is a valid argument for sigemptyset, which initialises it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        check(libc::sigemptyset(&mut set))?;
        if let Some(signal) = signal {
            check(libc::sigaddset(&mut set, signal))?;
        }
        Ok(set)
    }
}

/// Blocks SIGCHLD and returns its signalfd.
pub fn child_signals() -> io::Result<OwnedFd> {
    let set = signal_set(Some(libc::SIGCHLD))?;
    // SAFETY: `set` is initialised; an ignored SIGCHLD, which can be inherited, would reap by itself.
    unsafe {
        if libc::signal(libc::SIGCHLD, libc::SIG_DFL) == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        check(libc::sigprocmask(
            libc::SIG_BLOCK,
            &set,
            std::ptr::null_mut(),
        ))?;
        let fd = check(libc::signalfd(
            -1,
            &set,
            libc::SFD_CLOEXEC | libc::SFD_NONBLOCK,
        ))?;
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Tries to leave for a new user namespace; if that works, the process has changed.
pub fn user_namespace_refused() -> bool {
    // SAFETY: unshare reads no memory of ours.
    let result = unsafe { libc::unshare(libc::CLONE_NEWUSER) };
    // Any other error would not show that it is refused.
    result == -1
        && matches!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM | libc::ENOSPC | libc::EUSERS)
        )
}

/// Signals a whole process group. Never 0, 1 or -1, which would reach more than one group.
pub fn signal_group(group: u32, signal: i32) -> io::Result<()> {
    let group = i32::try_from(group).ok().filter(|group| *group > 1);
    let group = group.ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: kill reads no memory of ours.
    check(unsafe { libc::kill(-group, signal) }).map(drop)
}

/// The kernel marks its own timer with SI_KERNEL, which a program cannot send.
extern "C" fn overdue(_: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    // SAFETY: an SA_SIGINFO handler gets a valid record, and _exit is async-signal-safe.
    unsafe {
        if (*info).si_code == libc::SI_KERNEL {
            libc::_exit(1);
        }
    }
}

/// SIGALRM after `after`; zero switches the timer off.
fn alarm_after(after: Duration) -> io::Result<()> {
    let time = |time: Duration| libc::timeval {
        tv_sec: time.as_secs() as _,
        tv_usec: time.subsec_micros() as _,
    };
    let timer = libc::itimerval {
        it_value: time(after),
        // Again and again: a sent SIGALRM that is still pending swallows the timer's one.
        it_interval: time(after.min(Duration::from_millis(100))),
    };
    // SAFETY: reads `timer` only.
    check(unsafe { libc::setitimer(libc::ITIMER_REAL, &timer, std::ptr::null_mut()) }).map(drop)
}

/// Ends the process if `start` takes longer than `limit`: std waits for the exec, and a program
/// inside can stop the new process before it (ADR 3.5).
fn within<T>(limit: Duration, start: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let alarm = signal_set(Some(libc::SIGALRM))?;
    // SAFETY: the handler is async-signal-safe; the records are initialised.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = overdue as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        check(libc::sigaction(
            libc::SIGALRM,
            &action,
            std::ptr::null_mut(),
        ))?;
        check(libc::sigprocmask(
            libc::SIG_UNBLOCK,
            &alarm,
            std::ptr::null_mut(),
        ))?;
    }
    alarm_after(limit)?;
    let done = start();
    alarm_after(Duration::ZERO)?;
    // SAFETY: takes numbers only.
    if unsafe { libc::signal(libc::SIGALRM, libc::SIG_DFL) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    done
}

/// Starts `command` with default signals, a new session, at most 1024 open files
/// and, besides 0-2, only the descriptors in `keep`.
pub fn spawn(command: &mut Command, keep: &[BorrowedFd<'_>]) -> io::Result<Child> {
    spawn_within(command, keep, START_LIMIT)
}

fn spawn_within(
    command: &mut Command,
    keep: &[BorrowedFd<'_>],
    limit: Duration,
) -> io::Result<Child> {
    let keep: Vec<i32> = keep.iter().map(AsRawFd::as_raw_fd).collect();
    let none = signal_set(None)?;
    let mut files = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: writes into `files` only.
    check(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) })?;
    files.rlim_cur = files.rlim_cur.min(1024);
    let child = move || {
        // SAFETY: only async-signal-safe calls on values made before the fork or on the stack.
        unsafe {
            check(libc::setsid())?;
            check(libc::sigprocmask(
                libc::SIG_SETMASK,
                &none,
                std::ptr::null_mut(),
            ))?;
            // The raw call, as libc refuses the signals it keeps. All zero is SIG_DFL; 9 and 19 fail.
            let default = [0u64; 4];
            for signal in 1..=64 {
                let none_old = std::ptr::null_mut::<u64>();
                libc::syscall(libc::SYS_rt_sigaction, signal, &default, none_old, 8usize);
            }
            check(libc::setrlimit(libc::RLIMIT_NOFILE, &files))?;
            // Close-on-exec, not closed: std reports a failed exec through one of them.
            close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC)?;
            for &fd in &keep {
                check(libc::fcntl(fd, libc::F_SETFD, 0))?;
            }
        }
        Ok(())
    };
    // SAFETY: the closure neither allocates nor locks.
    unsafe { command.pre_exec(child) };
    within(limit, || command.spawn())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::process::{ExitStatus, Stdio};
    use std::time::Instant;

    const CASE: &str = "CRCR_TEST_CASE";

    fn query_alarm() -> (libc::sighandler_t, bool) {
        // SAFETY: both calls only write into the zeroed records.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            let mut timer: libc::itimerval = std::mem::zeroed();
            libc::sigaction(libc::SIGALRM, std::ptr::null(), &mut action);
            libc::getitimer(libc::ITIMER_REAL, &mut timer);
            let value = timer.it_value;
            (action.sa_sigaction, value.tv_sec != 0 || value.tv_usec != 0)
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
                let set = signal_set(Some(libc::SIGALRM)).unwrap();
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
    fn a_start_leaves_no_timer_and_no_handler() {
        assert_eq!(code(end(run("after"), |_| {})), Some(0));
    }
}
