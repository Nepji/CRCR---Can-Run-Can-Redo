//! The tag `no-net`. Each case first shows the network without it.
use crate::sandbox::world::{PROBE, World};

#[test]
#[ignore = "needs a real sandbox"]
fn only_the_own_loopback_and_no_pasta() {
    let world = World::new("no-net");
    world.program("home/Box/probe", PROBE);
    let ops = ["udp::10.0.2.2::9", "interfaces"];
    for tagged in [false, true] {
        if tagged {
            world.ok(&["tag", "@home/Box", "no-net"]);
        }
        let holder = world.hold();
        assert_eq!(world.pasta().is_none(), tagged);
        let inside = world.probe("home/Box/probe", &ops);
        if tagged {
            assert_eq!(inside, ["ENETUNREACH", "lo"]);
        } else {
            assert_eq!(inside[0], "EPERM");
        }
        world.open_gate("home/Box/gate");
        assert_eq!(holder.finish().code(), 0);
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox and systemd-resolved, which answers `localhost` itself"]
fn names_work_only_with_internet() {
    let own = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let server = own
        .lines()
        .find_map(|line| line.strip_prefix("nameserver "));
    if server.map(str::trim) != Some("127.0.0.53") {
        println!("NOT CHECKED: the name server of this host may ask others");
        return;
    }
    let world = World::new("names");
    world.program("home/Box/probe", PROBE);
    let host = world.on_host(&["name::localhost::127.0.0.53"]);
    assert_eq!(host, ["127.0.0.1"]);
    let ops = ["name::localhost::169.254.1.53", "read::/etc/resolv.conf"];
    let inside = world.probe("home/Box/probe", &ops);
    assert_eq!(inside, ["127.0.0.1", "nameserver 169.254.1.53"]);
    world.clean();
    world.ok(&["tag", "@home/Box", "no-net"]);
    let inside = world.probe("home/Box/probe", &ops[..1]);
    assert_eq!(inside, ["ENETUNREACH"]);
    world.clean();
}
