//! `socket` and `socketpair`, typed from the ADR table like the oracle of `general`.
use super::{ALLOW, EAFNOSUPPORT, X64, X86, at, fam_at};

const CALLS: [(u32, u32); 4] = [(X64, 41), (X64, 53), (X86, 359), (X86, 360)];

fn expected(arch: u32, nr: u32, args: [u64; 6]) -> u32 {
    match (arch, nr, args[0] as u32) {
        (X64, 41 | 53, 0 | 1 | 2 | 10 | 16) | (X86, 359 | 360, 0 | 1 | 2 | 10 | 16) => ALLOW,
        (X64, 41 | 53, _) | (X86, 359 | 360, _) => EAFNOSUPPORT,
        _ => ALLOW,
    }
}

#[test]
fn family_rows() {
    for (arch, nr) in CALLS {
        for family in [0, 1, 2, 10, 16] {
            assert_eq!(fam_at(arch, nr, family), ALLOW, "{arch:x} {nr} {family}");
        }
        for family in [3, 9, 11, 15, 17, 30, 38] {
            assert_eq!(
                fam_at(arch, nr, family),
                EAFNOSUPPORT,
                "{arch:x} {nr} {family}"
            );
        }
    }
}

#[test]
fn family_sweep() {
    for (arch, nr) in CALLS {
        for family in (0..=46).chain([u64::from(u32::MAX)]) {
            let want = expected(arch, nr, at(0, family));
            assert_eq!(fam_at(arch, nr, family), want, "{arch:x} {family}");
        }
    }
}

#[test]
fn family_high_bits() {
    for (arch, nr) in CALLS {
        assert_eq!(fam_at(arch, nr, 0x1_0000_0002), ALLOW);
        assert_eq!(fam_at(arch, nr, 0x1_0000_001e), EAFNOSUPPORT);
        assert_eq!(fam_at(arch, nr, 0x1_0000_0026), EAFNOSUPPORT);
    }
}

#[test]
fn family_other_calls() {
    for a0 in [0, 1, 17, 38, u64::MAX] {
        assert_eq!(fam_at(X86, 102, a0), ALLOW);
    }
    // neighbours, numbers of the other architecture, x32 and foreign
    for (arch, nr) in [
        (X64, 40),
        (X64, 42),
        (X64, 52),
        (X64, 54),
        (X64, 102),
        (X64, 359),
        (X64, 360),
        (X64, 0x4000_0029),
        (X64, 0x4000_0035),
        (X86, 41),
        (X86, 53),
        (X86, 358),
        (X86, 361),
        (0xC000_00B7, 41),
        (0xC000_00B7, 53),
        (0, 359),
        (0, 360),
    ] {
        assert_eq!(fam_at(arch, nr, 38), ALLOW, "{arch:x} {nr}");
    }
}
