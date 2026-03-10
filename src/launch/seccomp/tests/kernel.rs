use super::filters;
use std::os::fd::AsRawFd;
use std::process::{Command, Output};

const SCRIPT: &str = r#"
import ctypes, mmap, sys
libc = ctypes.CDLL(None, use_errno=True)
libc.syscall.restype = ctypes.c_long
def sys64(*args):
    r = libc.syscall(*[ctypes.c_uint64(a) for a in args])
    return ctypes.get_errno() if r == -1 else 0
if sys.argv[1] == "x32":
    sys64(0x40000000 + 39)
    sys.exit(print("alive"))
page = mmap.mmap(-1, 4096, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
page.write(bytes.fromhex("5389F889F389D131D2CD804863C05BC3"))
int80 = ctypes.CFUNCTYPE(ctypes.c_long, ctypes.c_long, ctypes.c_long, ctypes.c_long)(
    ctypes.addressof(ctypes.c_char.from_buffer(page)))
def sys32(nr, a=0, b=0):
    r = int80(nr, a, b)
    return -r if -4095 <= r < 0 else 0
if sys.argv[1] == "refused":
    # 17 (packet): even a broken filter would load no module
    pair = (ctypes.c_int * 2)()
    print("socketpair", sys64(53, 17, 3, 0, ctypes.addressof(pair)))
    sys.exit(print("socketpair32", sys32(360, 17, 3)))
print("ioctl", sys64(16, -1, 0x5412))
print("ioctl_high", sys64(16, -1, 0xffffffff00005412))
print("clone_newuser", sys64(56, 0x10000200, 0, 0, 0, 0))
print("clone3", sys64(435, 0, 0))
print("unshare", sys64(272, 0))
print("unshare32", sys32(310, 0))
print("setns", sys64(308, -1, 0))
print("setpriority", sys64(141, 0, 1, 0))
print("setpriority_high", sys64(141, 0, 0x100000001, 0))
print("socket", sys64(41, 17, 3, 0))
print("socket32", sys32(359, 17, 3))
print("unix_socket", sys64(41, 1, 1, 0))
pair = (ctypes.c_int * 2)()
print("unix_socketpair", sys64(53, 1, 1, 0, ctypes.addressof(pair)))
# the int80 stub passes no result pointer: EFAULT means the call reached the kernel
print("unix_socketpair32", sys32(360, 1, 1))
print("socketcall32", sys32(102, 1, 0))
print("nr_minus_1", sys64(-1))
"#;

/// name, errno without the filters (`None`: anything but EPERM), errno with them.
const CASES: &[(&str, Option<i32>, i32)] = &[
    ("ioctl", Some(9), 1),
    ("ioctl_high", Some(9), 1),
    ("clone_newuser", Some(22), 1),
    ("clone3", Some(22), 38),
    ("unshare", Some(0), 1),
    ("unshare32", Some(0), 1),
    ("setns", Some(9), 1),
    ("setpriority", None, 1),
    ("setpriority_high", None, 1),
    ("socket", Some(1), 97),
    ("socket32", Some(1), 97),
    // the same in both runs
    ("unix_socket", Some(0), 0),
    ("unix_socketpair", Some(0), 0),
    ("unix_socketpair32", Some(14), 14),
    ("socketcall32", Some(14), 14),
    ("nr_minus_1", Some(38), 38),
];

fn sandboxed(filtered: bool, mode: &str) -> Output {
    let mut bwrap = Command::new("/usr/bin/bwrap");
    bwrap.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
    bwrap.args(["--unshare-user", "--unshare-pid", "--unshare-net"]);
    bwrap.args(["--cap-drop", "ALL", "--die-with-parent"]);
    let made = filtered.then(|| filters().unwrap());
    for fd in made.iter().flat_map(|f| [&f.general, &f.families]) {
        rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::empty()).unwrap();
        bwrap.args(["--add-seccomp-fd", &fd.as_raw_fd().to_string()]);
    }
    bwrap.args(["--", "/usr/bin/python3", "-I", "-c", SCRIPT, mode]);
    bwrap.output().expect("start /usr/bin/bwrap")
}

fn errnos(filtered: bool, mode: &str) -> std::collections::HashMap<String, i32> {
    let out = sandboxed(filtered, mode);
    assert!(out.status.success(), "filtered={filtered}: {out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| line.split_once(' ').unwrap())
        .map(|(name, errno)| (name.to_string(), errno.parse().unwrap()))
        .collect()
}

#[test]
#[ignore = "real kernel test: needs bwrap and user namespaces; run outside any other sandbox"]
fn real_kernel() {
    let (control, filtered) = (errnos(false, "cases"), errnos(true, "cases"));
    let mut wrong = Vec::new();
    for &(name, without, with) in CASES {
        let (before, after) = (control[name], filtered[name]);
        println!("{name}: without {before}, with {after}");
        if !without.map_or(before != 1, |w| before == w) || after != with {
            wrong.push(format!(
                "{name}: {before} {after}, table {without:?} {with}"
            ));
        }
    }
    // refused socketpair: never without the filter
    let refused = errnos(true, "refused");
    for name in ["socketpair", "socketpair32"] {
        println!("{name}: with {}", refused[name]);
        if refused[name] != 97 {
            wrong.push(format!("{name}: {}, table 97", refused[name]));
        }
    }
    let (before, after) = (sandboxed(false, "x32"), sandboxed(true, "x32"));
    println!("x32: without {:?}, with {:?}", before.status, after.status);
    if before.stdout != b"alive\n" || after.status.code() != Some(159) {
        wrong.push(format!("x32: without {before:?}, with {after:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
