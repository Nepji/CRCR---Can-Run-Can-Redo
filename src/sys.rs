//! The only file with unsafe code. Owner by round: ADR 3.15.
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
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

/// The user at the other end. Not `rustix`: that fails if the peer has no number in this PID namespace.
pub fn peer_uid(socket: BorrowedFd<'_>) -> io::Result<u32> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of_val(&peer) as libc::socklen_t;
    // SAFETY: the kernel writes at most `size` bytes to `peer`; every value of its numbers is valid.
    check(unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        )
    })?;
    Ok(peer.uid)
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

fn signal_set(signals: &[i32]) -> io::Result<libc::sigset_t> {
    // SAFETY: a zeroed set is a valid argument for sigemptyset, which initialises it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        check(libc::sigemptyset(&mut set))?;
        for &signal in signals {
            check(libc::sigaddset(&mut set, signal))?;
        }
        Ok(set)
    }
}

/// Default action, then blocked; returns the signalfd. SIGHUP and SIGTSTP that were ignored stay
/// ignored and are left out.
pub fn signals(which: &[i32]) -> io::Result<OwnedFd> {
    let mut wanted = Vec::new();
    for &signal in which {
        // SAFETY: the query writes into `old` only, and the other call takes numbers.
        unsafe {
            // Asked first: a hangup during a moment of default action would end what `nohup` started.
            let mut old: libc::sigaction = std::mem::zeroed();
            check(libc::sigaction(signal, std::ptr::null(), &mut old))?;
            if old.sa_sigaction == libc::SIG_IGN && [libc::SIGHUP, libc::SIGTSTP].contains(&signal)
            {
                continue;
            }
            if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        wanted.push(signal);
    }
    let set = signal_set(&wanted)?;
    // SAFETY: `set` is initialised.
    unsafe {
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

/// The next signal number; None if there is none now. Never waits.
pub fn next_signal(signals: BorrowedFd<'_>) -> io::Result<Option<i32>> {
    let mut record = [0u8; size_of::<libc::signalfd_siginfo>()];
    match rustix::io::read(signals, &mut record) {
        // `ssi_signo` is the first field.
        Ok(_) => Ok(Some(i32::from_ne_bytes([
            record[0], record[1], record[2], record[3],
        ]))),
        Err(rustix::io::Errno::AGAIN) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// To the calling thread, so that it has acted before this returns, whatever other threads do.
pub fn raise(signal: i32) {
    // SAFETY: takes a number only; it fails only for one that is no signal.
    unsafe { libc::raise(signal) };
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

/// What TIOCSTI on `/dev/null` answers: ENOTTY, or EPERM where a filter stands in front.
pub fn tiocsti_errno() -> i32 {
    let null = match std::fs::File::open("/dev/null") {
        Ok(null) => null,
        Err(error) => return error.raw_os_error().unwrap_or(0),
    };
    let byte = 0u8;
    // SAFETY: TIOCSTI reads the one byte behind the pointer.
    let result = unsafe { libc::ioctl(null.as_raw_fd(), libc::TIOCSTI, &raw const byte) };
    check(result).map_or_else(|error| error.raw_os_error().unwrap_or(0), |_| 0)
}

/// Signals a whole process group. Never 0, 1 or -1, which would reach more than one group.
pub fn signal_group(group: u32, signal: i32) -> io::Result<()> {
    let group = i32::try_from(group).ok().filter(|group| *group > 1);
    let group = group.ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: kill reads no memory of ours.
    check(unsafe { libc::kill(-group, signal) }).map(drop)
}

/// SAFETY: `address` is null or a socket address as long as its family says.
unsafe fn ip(address: *const libc::sockaddr) -> Option<IpAddr> {
    // SAFETY: the caller's promise.
    unsafe {
        match i32::from(address.as_ref()?.sa_family) {
            libc::AF_INET => {
                let ipv4 = address.cast::<libc::sockaddr_in>().read_unaligned();
                Some(Ipv4Addr::from_bits(u32::from_be(ipv4.sin_addr.s_addr)).into())
            }
            libc::AF_INET6 => {
                let ipv6 = address.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(Ipv6Addr::from(ipv6.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

/// Every address of the host with the length of its network.
pub fn networks() -> io::Result<Vec<(IpAddr, u32)>> {
    let mut found = Vec::new();
    let mut first = std::ptr::null_mut();
    // SAFETY: writes the head of a list into `first`; it and all it points to live until freeifaddrs.
    unsafe {
        check(libc::getifaddrs(&mut first))?;
        let mut next = first;
        while let Some(entry) = next.as_ref() {
            next = entry.ifa_next;
            if let Some(address) = ip(entry.ifa_addr) {
                found.push((address, ip(entry.ifa_netmask)));
            }
        }
        libc::freeifaddrs(first);
    }
    let length = |mask| {
        let (length, ones) = match mask {
            IpAddr::V4(mask) => (mask.to_bits().leading_ones(), mask.to_bits().count_ones()),
            IpAddr::V6(mask) => (mask.to_bits().leading_ones(), mask.to_bits().count_ones()),
        };
        (length == ones).then_some(length)
    };
    let found = found.into_iter();
    found
        .map(|(address, mask)| Some((address, length(mask?)?)))
        .collect::<Option<_>>()
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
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
    let alarm = signal_set(&[libc::SIGALRM])?;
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
    let none = signal_set(&[])?;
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
mod tests;
