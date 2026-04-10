use super::*;
use crate::launch::protocol::{MaskSeen, PinSeen};

fn identity(ino: &str) -> Identity {
    Identity {
        ino: ino.into(),
        btime: "1.000000000".into(),
        fsid: String::new(),
    }
}

fn pin(path: &str, ino: &str) -> PinSeen {
    PinSeen {
        path: path.into(),
        identity: Some(identity(ino)),
    }
}

fn mask(path: &str) -> MaskSeen {
    MaskSeen {
        path: path.into(),
        empty: true,
        read_only: true,
    }
}

fn right() -> Checks {
    Checks {
        pid: 1,
        no_new_privs: 1,
        seccomp: 2,
        cap_eff: 0,
        cap_prm: 0,
        cap_bnd: 0,
        root_read_only: true,
        etc_read_only: true,
        vsock_refused: true,
        userns_refused: true,
        pins: vec![pin("/a", "1"), pin("/b", "2")],
        masks: vec![mask("/c"), mask("/d")],
        interfaces: vec!["lo".into()],
    }
}

#[test]
fn every_wrong_value_is_named() {
    let pins = ["/a".to_string(), "/b".to_string()];
    let identities = [identity("1"), identity("2")];
    let masks = ["/c".to_string(), "/d".to_string()];
    assert_eq!(check(&right(), &pins, &identities, &masks), Ok(()));
    assert_eq!(
        check(&right(), &pins, &identities[..1], &masks),
        Err("pins")
    );

    type Change = fn(&mut Checks);
    let wrong: [(&str, Change); 28] = [
        ("pid", |c| c.pid = 2),
        ("no_new_privs", |c| c.no_new_privs = 0),
        ("seccomp", |c| c.seccomp = 0),
        ("seccomp", |c| c.seccomp = 1),
        ("cap_eff", |c| c.cap_eff = 1),
        ("cap_prm", |c| c.cap_prm = 1 << 40),
        ("cap_bnd", |c| c.cap_bnd = 1),
        ("root_read_only", |c| c.root_read_only = false),
        ("etc_read_only", |c| c.etc_read_only = false),
        ("vsock_refused", |c| c.vsock_refused = false),
        ("userns_refused", |c| c.userns_refused = false),
        ("pins", |c| c.pins.clear()),
        ("pins", |c| drop(c.pins.pop())),
        ("pins", |c| c.pins.push(pin("/e", "3"))),
        ("pins", |c| c.pins.swap(0, 1)),
        ("pins", |c| c.pins[1].path = "/x".into()),
        ("pins", |c| c.pins[1].identity = None),
        ("pins", |c| c.pins[1].identity = Some(identity("1"))),
        ("masks", |c| c.masks.clear()),
        ("masks", |c| drop(c.masks.pop())),
        ("masks", |c| c.masks.push(mask("/e"))),
        ("masks", |c| c.masks.swap(0, 1)),
        ("masks", |c| c.masks[1].empty = false),
        ("masks", |c| c.masks[1].read_only = false),
        ("interfaces", |c| c.interfaces.clear()),
        ("interfaces", |c| c.interfaces.insert(0, "eth0".into())),
        ("interfaces", |c| c.interfaces.push("eth0".into())),
        ("interfaces", |c| c.interfaces = vec!["eth0".into()]),
    ];
    for (index, (field, change)) in wrong.into_iter().enumerate() {
        let mut seen = right();
        change(&mut seen);
        let answer = check(&seen, &pins, &identities, &masks);
        assert_eq!(answer, Err(field), "case {index}");
    }
}
