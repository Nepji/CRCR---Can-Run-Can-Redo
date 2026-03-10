//! The two filters of ADR 3.9. Arguments are compared by their low 32 bits, as the kernel does.
use crate::error::{Error, Kind, Result};
use crate::launch::bpf::{Instruction, JEQ, JGE, JSET, LD, RET, bytes};
use rustix::fs::{MemfdFlags, memfd_create};
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::OwnedFd;

#[derive(Debug)]
pub struct Filters {
    pub general: OwnedFd,
    pub families: OwnedFd,
}

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const AUDIT_ARCH_I386: u32 = 0x4000_0003;

const ALLOW: u32 = 0x7fff_0000;
const KILL: u32 = 0x8000_0000; // whole process
const ERRNO: u32 = 0x0005_0000;
const EPERM: u32 = ERRNO | 1;
const ENOSYS: u32 = ERRNO | 38;
const EAFNOSUPPORT: u32 = ERRNO | 97;

// offsets in seccomp_data
const NR: u32 = 0;
const ARCH: u32 = 4;
const fn arg(i: u32) -> u32 {
    16 + 8 * i // low half; the high half is never loaded
}

/// x86_64 number, i386 number, answer. No number occurs in two rows of these tables.
const DENIED: &[(Option<u32>, u32, u32)] = &[
    (Some(435), 435, ENOSYS), // clone3
    (Some(428), 428, ENOSYS), // open_tree
    (Some(429), 429, ENOSYS), // move_mount
    (Some(430), 430, ENOSYS), // fsopen
    (Some(431), 431, ENOSYS), // fsconfig
    (Some(432), 432, ENOSYS), // fsmount
    (Some(433), 433, ENOSYS), // fspick
    (Some(442), 442, ENOSYS), // mount_setattr
    (Some(272), 310, EPERM),  // unshare
    (Some(308), 346, EPERM),  // setns
    (Some(165), 21, EPERM),   // mount
    (None, 22, EPERM),        // umount
    (Some(166), 52, EPERM),   // umount2
    (Some(155), 217, EPERM),  // pivot_root
    (Some(161), 61, EPERM),   // chroot
    (Some(101), 26, EPERM),   // ptrace
    (Some(298), 336, EPERM),  // perf_event_open
    (Some(321), 357, EPERM),  // bpf
    (Some(323), 374, EPERM),  // userfaultfd
    (Some(425), 425, EPERM),  // io_uring_setup
    (Some(248), 286, EPERM),  // add_key
    (Some(250), 288, EPERM),  // keyctl
    (Some(249), 287, EPERM),  // request_key
    (Some(103), 103, EPERM),  // syslog
    (Some(134), 86, EPERM),   // uselib
    (Some(163), 51, EPERM),   // acct
    (Some(179), 131, EPERM),  // quotactl
    (Some(279), 317, EPERM),  // move_pages
    (Some(256), 294, EPERM),  // migrate_pages
    (Some(237), 274, EPERM),  // mbind
    (Some(239), 275, EPERM),  // get_mempolicy
    (Some(238), 276, EPERM),  // set_mempolicy
    (Some(246), 283, EPERM),  // kexec_load
    (Some(175), 128, EPERM),  // init_module
    (Some(313), 350, EPERM),  // finit_module
    (Some(176), 129, EPERM),  // delete_module
];

/// Calls aimed at pid 1 (the supervisor): x86_64 number, i386 number, index of the pid argument.
const PID1: &[(u32, u32, u32)] = &[
    (302, 340, 0), // prlimit64
    (142, 154, 0), // sched_setparam
    (144, 156, 0), // sched_setscheduler
    (203, 241, 0), // sched_setaffinity
    (314, 351, 0), // sched_setattr
    (141, 97, 1),  // setpriority
    (251, 289, 1), // ioprio_set
];

const IOCTL: (u32, u32) = (16, 54);
const TIOCSTI: u32 = 0x5412;
const TIOCLINUX: u32 = 0x541C;
const CLONE: (u32, u32) = (56, 120);
const CLONE_NEWUSER: u32 = 0x1000_0000;

// i386 `socketcall` stays open: its family is behind a pointer
const SOCKET: (u32, u32) = (41, 359);
const SOCKETPAIR: (u32, u32) = (53, 360);
const FAMILIES: [u32; 5] = [0, 1, 2, 10, 16]; // unspec, unix, inet, inet6, netlink

const fn op(code: u16, k: u32, jt: u8, jf: u8) -> Instruction {
    Instruction::new(code, k, jt, jf)
}

const fn ret(answer: u32) -> Instruction {
    op(RET, answer, 0, 0)
}

/// The part of `general` for one architecture; it returns on every path.
fn block(native: bool) -> Vec<Instruction> {
    let pick = |(x86_64, i386): (u32, u32)| if native { x86_64 } else { i386 };
    let mut p = vec![op(LD, NR, 0, 0)];
    if native {
        // x32 numbers carry this bit; -1 is what a tracer leaves behind
        p.extend([
            op(JGE, 0x4000_0000, 0, 2),
            op(JEQ, u32::MAX, 1, 0),
            ret(KILL),
        ]);
    }
    for &(x86_64, i386, answer) in DENIED {
        if let Some(nr) = if native { x86_64 } else { Some(i386) } {
            p.extend([op(JEQ, nr, 0, 1), ret(answer)]);
        }
    }
    for &(x86_64, i386, pid) in PID1 {
        p.extend([
            op(JEQ, pick((x86_64, i386)), 0, 4),
            op(LD, arg(pid), 0, 0),
            op(JEQ, 1, 0, 1),
            ret(EPERM),
            ret(ALLOW),
        ]);
    }
    p.extend([
        op(JEQ, pick(IOCTL), 0, 5),
        op(LD, arg(1), 0, 0),
        op(JEQ, TIOCSTI, 1, 0),
        op(JEQ, TIOCLINUX, 0, 1),
        ret(EPERM),
        ret(ALLOW),
        // must stay directly before the final allow: the accumulator no longer holds the number
        op(JEQ, pick(CLONE), 0, 3),
        op(LD, arg(0), 0, 0),
        op(JSET, CLONE_NEWUSER, 0, 1),
        ret(EPERM),
        ret(ALLOW),
    ]);
    p
}

fn general() -> Vec<Instruction> {
    let native = block(true);
    let over = u8::try_from(native.len()).expect("the x86_64 block fits one jump");
    let mut p = vec![op(LD, ARCH, 0, 0), op(JEQ, AUDIT_ARCH_X86_64, 0, over)];
    p.extend(native);
    p.extend([op(JEQ, AUDIT_ARCH_I386, 1, 0), ret(KILL)]);
    p.extend(block(false));
    p
}

fn families() -> Vec<Instruction> {
    let mut p = vec![
        op(LD, ARCH, 0, 0),
        op(JEQ, AUDIT_ARCH_X86_64, 0, 3),
        op(LD, NR, 0, 0),
        op(JEQ, SOCKET.0, 6, 0),
        op(JEQ, SOCKETPAIR.0, 5, 4),
        op(JEQ, AUDIT_ARCH_I386, 0, 3),
        op(LD, NR, 0, 0),
        op(JEQ, SOCKET.1, 2, 0),
        op(JEQ, SOCKETPAIR.1, 1, 0),
        ret(ALLOW),
        op(LD, arg(0), 0, 0),
    ];
    for family in FAMILIES {
        p.extend([op(JEQ, family, 0, 1), ret(ALLOW)]);
    }
    p.push(ret(EAFNOSUPPORT));
    p
}

/// A memfd holding the program, rewound: `bwrap` reads from the current offset.
fn memfd(name: &str, program: &[Instruction]) -> io::Result<OwnedFd> {
    let mut file = File::from(memfd_create(name, MemfdFlags::CLOEXEC)?);
    file.write_all(&bytes(program))?;
    file.rewind()?;
    Ok(file.into())
}

/// Both filters of ADR 3.9 as memfds.
pub fn filters() -> Result<Filters> {
    let make = |name, program: Vec<Instruction>| {
        memfd(name, &program).map_err(|cause| {
            Error::new(
                Kind::Failed,
                "build_failed",
                vec![("part", "filters".into())],
            )
            .because(cause)
        })
    };
    Ok(Filters {
        general: make("crcr-seccomp-general", general())?,
        families: make("crcr-seccomp-families", families())?,
    })
}

#[cfg(test)]
mod tests;
