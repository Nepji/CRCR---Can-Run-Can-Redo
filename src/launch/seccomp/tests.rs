use super::{families, filters, general};
use crate::launch::bpf::{bytes, run};
use std::io::Read;
use std::os::fd::OwnedFd;

mod families;
mod kernel;

// Typed from the ADR table: the oracle shares nothing with the product code.
const X64: u32 = 0xC000_003E;
const X86: u32 = 0x4000_0003;
const ALLOW: u32 = 0x7fff_0000;
const KILL: u32 = 0x8000_0000;
const EPERM: u32 = 0x0005_0000 | 1;
const ENOSYS: u32 = 0x0005_0000 | 38;
const EAFNOSUPPORT: u32 = 0x0005_0000 | 97;
const NEWUSER: u32 = 0x1000_0000;

#[rustfmt::skip]
fn expected(arch: u32, nr: u32, args: [u64; 6]) -> u32 {
    let (a0, a1) = (args[0] as u32, args[1] as u32);
    let tty = a1 == 0x5412 || a1 == 0x541C;
    match arch {
        X64 if nr >= 0x4000_0000 && nr != 0xffff_ffff => KILL,
        X64 => match nr {
            16 if tty => EPERM,
            302 | 142 | 144 | 203 | 314 if a0 == 1 => EPERM,
            141 | 251 if a1 == 1 => EPERM,
            56 if a0 & NEWUSER != 0 => EPERM,
            435 | 428..=433 | 442 => ENOSYS,
            272 | 308 | 165 | 166 | 155 | 161 | 101 | 298 | 321 | 323 | 425 | 248 | 250 | 249 => EPERM,
            103 | 134 | 163 | 179 | 279 | 256 | 237 | 239 | 238 | 246 | 175 | 313 | 176 => EPERM,
            _ => ALLOW,
        },
        X86 => match nr {
            54 if tty => EPERM,
            340 | 154 | 156 | 241 | 351 if a0 == 1 => EPERM,
            97 | 289 if a1 == 1 => EPERM,
            120 if a0 & NEWUSER != 0 => EPERM,
            435 | 428..=433 | 442 => ENOSYS,
            310 | 346 | 21 | 22 | 52 | 217 | 61 | 26 | 336 | 357 | 374 | 425 | 286 | 288 | 287 => EPERM,
            103 | 86 | 51 | 131 | 317 | 294 | 274 | 275 | 276 | 283 | 128 | 350 | 129 => EPERM,
            _ => ALLOW,
        },
        _ => KILL,
    }
}

fn data(arch: u32, nr: u32, args: [u64; 6]) -> [u8; 64] {
    let mut data = [0; 64];
    data[..4].copy_from_slice(&nr.to_le_bytes());
    data[4..8].copy_from_slice(&arch.to_le_bytes());
    for (i, arg) in args.iter().enumerate() {
        data[16 + 8 * i..24 + 8 * i].copy_from_slice(&arg.to_le_bytes());
    }
    data
}

fn gen_at(arch: u32, nr: u32, args: [u64; 6]) -> u32 {
    run(&general(), &data(arch, nr, args)).unwrap()
}

fn fam_at(arch: u32, nr: u32, a0: u64) -> u32 {
    run(&families(), &data(arch, nr, [a0, 0, 0, 0, 0, 0])).unwrap()
}

/// All arguments 0 except the given one.
fn at(index: usize, value: u64) -> [u64; 6] {
    let mut args = [0; 6];
    args[index] = value;
    args
}

#[test]
#[rustfmt::skip]
fn every_row() {
    for command in [0x5412, 0x541C] {
        assert_eq!(gen_at(X64, 16, at(1, command)), EPERM);
        assert_eq!(gen_at(X86, 54, at(1, command)), EPERM);
    }
    for (x64, x86, arg) in [(302, 340, 0), (142, 154, 0), (144, 156, 0), (203, 241, 0), (314, 351, 0), (141, 97, 1), (251, 289, 1)] {
        assert_eq!(gen_at(X64, x64, at(arg, 1)), EPERM, "{x64}");
        assert_eq!(gen_at(X86, x86, at(arg, 1)), EPERM, "{x86}");
    }
    assert_eq!(gen_at(X64, 56, at(0, 0x1000_0000)), EPERM);
    assert_eq!(gen_at(X86, 120, at(0, 0x1000_0000)), EPERM);
    for nr in [435, 428, 429, 430, 431, 432, 433, 442] {
        assert_eq!((gen_at(X64, nr, [0; 6]), gen_at(X86, nr, [0; 6])), (ENOSYS, ENOSYS), "{nr}");
    }
    for (x64, x86) in [
        (272, 310), (308, 346), (165, 21), (166, 52), (155, 217), (161, 61), (101, 26), (298, 336), (321, 357),
        (323, 374), (425, 425), (248, 286), (250, 288), (249, 287), (103, 103), (134, 86), (163, 51), (179, 131),
        (279, 317), (256, 294), (237, 274), (239, 275), (238, 276), (246, 283), (175, 128), (313, 350), (176, 129),
    ] {
        assert_eq!(gen_at(X64, x64, [0; 6]), EPERM, "{x64}");
        assert_eq!(gen_at(X86, x86, [0; 6]), EPERM, "{x86}");
    }
    assert_eq!(gen_at(X86, 22, [0; 6]), EPERM); // umount
    for (arch, nr) in [(X64, 317), (X86, 354), (X86, 102), (X64, 0)] {
        assert_eq!(gen_at(arch, nr, [0; 6]), ALLOW, "{nr}");
    }
}

#[test]
fn sweep() {
    let sets = [
        [0; 6],
        [1; 6],
        [u64::MAX; 6],
        at(0, 1),
        at(1, 1),
        at(1, 0x5412),
        at(0, 0x1000_0000),
    ];
    let program = general();
    for arch in [X64, X86] {
        for nr in 0..=600 {
            for args in sets {
                assert_eq!(
                    run(&program, &data(arch, nr, args)).unwrap(),
                    expected(arch, nr, args),
                    "{arch:x} {nr} {args:x?}"
                );
            }
        }
    }
}

#[test]
fn value_neighbours() {
    for (arch, ioctl, setpriority, prlimit, clone) in
        [(X64, 16, 141, 302, 56), (X86, 54, 97, 340, 120)]
    {
        for command in [0x5411, 0x5413, 0x541B, 0x541D] {
            assert_eq!(gen_at(arch, ioctl, at(1, command)), ALLOW);
        }
        for pid in [0, 2] {
            assert_eq!(gen_at(arch, prlimit, at(0, pid)), ALLOW);
            assert_eq!(gen_at(arch, setpriority, at(1, pid)), ALLOW);
        }
        for flags in [0x0800_0000, 0x2000_0000, 0x0fff_ffff] {
            assert_eq!(gen_at(arch, clone, at(0, flags)), ALLOW);
        }
        assert_eq!(gen_at(arch, clone, at(0, 0x1000_0000 | 17)), EPERM);
    }
}

#[test]
fn wrong_position() {
    for (arch, ioctl, setpriority, prlimit) in [(X64, 16, 141, 302), (X86, 54, 97, 340)] {
        assert_eq!(gen_at(arch, ioctl, at(0, 0x5412)), ALLOW);
        assert_eq!(gen_at(arch, ioctl, at(2, 0x5412)), ALLOW);
        assert_eq!(gen_at(arch, prlimit, at(1, 1)), ALLOW);
        assert_eq!(gen_at(arch, setpriority, at(0, 1)), ALLOW);
    }
}

#[test]
fn high_bits() {
    for (arch, ioctl, prlimit, clone) in [(X64, 16, 302, 56), (X86, 54, 340, 120)] {
        assert_eq!(gen_at(arch, ioctl, at(1, 0xffff_ffff_0000_5412)), EPERM);
        assert_eq!(gen_at(arch, prlimit, at(0, 0x1_0000_0001)), EPERM);
        assert_eq!(gen_at(arch, clone, at(0, 0x1_1000_0000)), EPERM);
        assert_eq!(gen_at(arch, clone, at(0, 0x1000_0000_0000_0000)), ALLOW);
    }
}

#[test]
fn x32() {
    assert_eq!(gen_at(X64, 0x3fff_ffff, [0; 6]), ALLOW);
    for nr in [
        0x4000_0000,
        0x4000_0000 + 39,
        0x4000_0000 + 165,
        0xffff_fffe,
    ] {
        assert_eq!(gen_at(X64, nr, [0; 6]), KILL, "{nr:x}");
        assert_eq!(gen_at(X86, nr, [0; 6]), ALLOW, "{nr:x}");
    }
    assert_eq!(gen_at(X64, 0xffff_ffff, [0; 6]), ALLOW);
    assert_eq!(gen_at(X86, 0xffff_ffff, [0; 6]), ALLOW);
}

#[test]
fn foreign_architectures() {
    for arch in [
        0xC000_00B7,
        0x4000_0028,
        0xC000_00F3,
        0,
        u32::MAX,
        0x4000_003E,
        0xC000_0003,
    ] {
        for nr in [0, 41, 165, u32::MAX] {
            assert_eq!(gen_at(arch, nr, [0; 6]), KILL, "{arch:x} {nr}");
        }
    }
}

#[test]
fn same_number_other_call() {
    assert_eq!(
        (gen_at(X64, 165, [0; 6]), gen_at(X86, 165, [0; 6])),
        (EPERM, ALLOW)
    );
    assert_eq!(
        (gen_at(X64, 21, [0; 6]), gen_at(X86, 21, [0; 6])),
        (ALLOW, EPERM)
    );
}

#[test]
fn x86_64_numbers_are_libc() {
    let nr = |n: libc::c_long| u32::try_from(n).unwrap();
    for (call, args) in [
        (libc::SYS_ioctl, at(1, 0x5412)),
        (libc::SYS_clone, at(0, 0x1000_0000)),
        (libc::SYS_prlimit64, at(0, 1)),
        (libc::SYS_sched_setparam, at(0, 1)),
        (libc::SYS_sched_setscheduler, at(0, 1)),
        (libc::SYS_sched_setaffinity, at(0, 1)),
        (libc::SYS_sched_setattr, at(0, 1)),
        (libc::SYS_setpriority, at(1, 1)),
        (libc::SYS_ioprio_set, at(1, 1)),
    ] {
        assert_eq!(gen_at(X64, nr(call), args), EPERM, "{call}");
    }
    for call in [
        libc::SYS_clone3,
        libc::SYS_open_tree,
        libc::SYS_move_mount,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_fspick,
        libc::SYS_mount_setattr,
    ] {
        assert_eq!(gen_at(X64, nr(call), [0; 6]), ENOSYS, "{call}");
    }
    for call in [
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_ptrace,
        libc::SYS_perf_event_open,
        libc::SYS_bpf,
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_add_key,
        libc::SYS_keyctl,
        libc::SYS_request_key,
        libc::SYS_syslog,
        libc::SYS_uselib,
        libc::SYS_acct,
        libc::SYS_quotactl,
        libc::SYS_move_pages,
        libc::SYS_migrate_pages,
        libc::SYS_mbind,
        libc::SYS_get_mempolicy,
        libc::SYS_set_mempolicy,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
    ] {
        assert_eq!(gen_at(X64, nr(call), [0; 6]), EPERM, "{call}");
    }
    assert_eq!(gen_at(X64, nr(libc::SYS_seccomp), [0; 6]), ALLOW);
    for call in [libc::SYS_socket, libc::SYS_socketpair] {
        assert_eq!(fam_at(X64, nr(call), 17), EAFNOSUPPORT);
    }
}

#[test]
fn lengths() {
    assert_eq!((general().len(), families().len()), (243, 22));
    for program in [general(), families()] {
        assert!(run(&program, &[0; 64]).is_ok());
    }
}

fn read_all(fd: OwnedFd) -> Vec<u8> {
    let flags = rustix::io::fcntl_getfd(&fd).unwrap();
    assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
    let mut content = Vec::new();
    std::fs::File::from(fd).read_to_end(&mut content).unwrap();
    content
}

#[test]
fn memfds() {
    for _ in 0..2 {
        let made = filters().unwrap();
        assert_eq!(read_all(made.general), bytes(&general()));
        assert_eq!(read_all(made.families), bytes(&families()));
    }
}

#[test]
fn snapshot() {
    for (program, text) in [(general(), GENERAL), (families(), FAMILIES)] {
        let words: Vec<String> = program
            .iter()
            .map(|i| format!("{:04x}{:02x}{:02x}{:08x}", i.code, i.jt, i.jf, i.k))
            .collect();
        assert_eq!(words, text.split_whitespace().collect::<Vec<_>>());
    }
}

const GENERAL: &str = "
0020000000000004 00150078c000003e 0020000000000000 0035000240000000 00150100ffffffff 0006000080000000 00150001000001b3 0006000000050026
00150001000001ac 0006000000050026 00150001000001ad 0006000000050026 00150001000001ae 0006000000050026 00150001000001af 0006000000050026
00150001000001b0 0006000000050026 00150001000001b1 0006000000050026 00150001000001ba 0006000000050026 0015000100000110 0006000000050001
0015000100000134 0006000000050001 00150001000000a5 0006000000050001 00150001000000a6 0006000000050001 001500010000009b 0006000000050001
00150001000000a1 0006000000050001 0015000100000065 0006000000050001 001500010000012a 0006000000050001 0015000100000141 0006000000050001
0015000100000143 0006000000050001 00150001000001a9 0006000000050001 00150001000000f8 0006000000050001 00150001000000fa 0006000000050001
00150001000000f9 0006000000050001 0015000100000067 0006000000050001 0015000100000086 0006000000050001 00150001000000a3 0006000000050001
00150001000000b3 0006000000050001 0015000100000117 0006000000050001 0015000100000100 0006000000050001 00150001000000ed 0006000000050001
00150001000000ef 0006000000050001 00150001000000ee 0006000000050001 00150001000000f6 0006000000050001 00150001000000af 0006000000050001
0015000100000139 0006000000050001 00150001000000b0 0006000000050001 001500040000012e 0020000000000010 0015000100000001 0006000000050001
000600007fff0000 001500040000008e 0020000000000010 0015000100000001 0006000000050001 000600007fff0000 0015000400000090 0020000000000010
0015000100000001 0006000000050001 000600007fff0000 00150004000000cb 0020000000000010 0015000100000001 0006000000050001 000600007fff0000
001500040000013a 0020000000000010 0015000100000001 0006000000050001 000600007fff0000 001500040000008d 0020000000000018 0015000100000001
0006000000050001 000600007fff0000 00150004000000fb 0020000000000018 0015000100000001 0006000000050001 000600007fff0000 0015000500000010
0020000000000018 0015010000005412 001500010000541c 0006000000050001 000600007fff0000 0015000300000038 0020000000000010 0045000110000000
0006000000050001 000600007fff0000 0015010040000003 0006000080000000 0020000000000000 00150001000001b3 0006000000050026 00150001000001ac
0006000000050026 00150001000001ad 0006000000050026 00150001000001ae 0006000000050026 00150001000001af 0006000000050026 00150001000001b0
0006000000050026 00150001000001b1 0006000000050026 00150001000001ba 0006000000050026 0015000100000136 0006000000050001 001500010000015a
0006000000050001 0015000100000015 0006000000050001 0015000100000016 0006000000050001 0015000100000034 0006000000050001 00150001000000d9
0006000000050001 001500010000003d 0006000000050001 001500010000001a 0006000000050001 0015000100000150 0006000000050001 0015000100000165
0006000000050001 0015000100000176 0006000000050001 00150001000001a9 0006000000050001 001500010000011e 0006000000050001 0015000100000120
0006000000050001 001500010000011f 0006000000050001 0015000100000067 0006000000050001 0015000100000056 0006000000050001 0015000100000033
0006000000050001 0015000100000083 0006000000050001 001500010000013d 0006000000050001 0015000100000126 0006000000050001 0015000100000112
0006000000050001 0015000100000113 0006000000050001 0015000100000114 0006000000050001 001500010000011b 0006000000050001 0015000100000080
0006000000050001 001500010000015e 0006000000050001 0015000100000081 0006000000050001 0015000400000154 0020000000000010 0015000100000001
0006000000050001 000600007fff0000 001500040000009a 0020000000000010 0015000100000001 0006000000050001 000600007fff0000 001500040000009c
0020000000000010 0015000100000001 0006000000050001 000600007fff0000 00150004000000f1 0020000000000010 0015000100000001 0006000000050001
000600007fff0000 001500040000015f 0020000000000010 0015000100000001 0006000000050001 000600007fff0000 0015000400000061 0020000000000018
0015000100000001 0006000000050001 000600007fff0000 0015000400000121 0020000000000018 0015000100000001 0006000000050001 000600007fff0000
0015000500000036 0020000000000018 0015010000005412 001500010000541c 0006000000050001 000600007fff0000 0015000300000078 0020000000000010
0045000110000000 0006000000050001 000600007fff0000
";

const FAMILIES: &str = "
0020000000000004 00150003c000003e 0020000000000000 0015060000000029 0015050400000035 0015000340000003 0020000000000000 0015020000000167
0015010000000168 000600007fff0000 0020000000000010 0015000100000000 000600007fff0000 0015000100000001 000600007fff0000 0015000100000002
000600007fff0000 001500010000000a 000600007fff0000 0015000100000010 000600007fff0000 0006000000050061
";
