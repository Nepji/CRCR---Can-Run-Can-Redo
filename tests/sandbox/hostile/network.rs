//! What a program with internet reaches. Nothing here sends to a machine other than this one.
use crate::sandbox::world::{PROBE, World, kill, until};
use rustix::process::Signal;
use std::io::Write;
use std::net::{TcpListener, UdpSocket};

const NO_IPV6: [&str; 3] = ["ENETUNREACH", "EADDRNOTAVAIL", "EAFNOSUPPORT"];

fn world(name: &str) -> World {
    let world = World::new(name);
    world.program("home/Box/probe", PROBE);
    world
}

/// Says `reached` to everybody; gives the port. Not one the system chooses: `pasta` never forwards those.
fn listen(address: &str) -> u16 {
    let listener = (20_000..30_000)
        .find_map(|port| TcpListener::bind((address, port)).ok())
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let _ = client.write_all(b"reached");
        }
    });
    port
}

/// The address of this host in its network. `connect` sends nothing.
fn own_address() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().unwrap().ip().to_string())
}

fn slices(all: &[String]) -> Vec<&str> {
    all.iter().map(String::as_str).collect()
}

#[test]
#[ignore = "needs a real sandbox"]
fn the_host_and_private_addresses_are_closed() {
    let world = world("closed");
    let mut hosts = vec!["127.0.0.1".to_string(), "::1".into()];
    match own_address() {
        Some(own) => hosts.push(own),
        None => println!("not checked: this host has no address in a network"),
    }
    let ports: Vec<u16> = hosts.iter().map(|host| listen(host)).collect();
    let at = |host: &str, port: &u16| format!("tcp::{host}::{port}");
    let mut ops: Vec<String> = (hosts.iter().zip(&ports))
        .map(|(host, port)| at(host, port))
        .collect();
    let host = world.on_host(&slices(&ops));
    assert!(host.iter().all(|answer| answer == "reached"), "{host:?}");
    ops.extend(ports.iter().map(|port| at("10.0.2.2", port)));
    let inside = world.probe("home/Box/probe", &slices(&ops));
    // By number: the address of the host is not printed.
    for (number, answer) in inside.iter().enumerate() {
        // The first two are the sandbox's own `lo`; the others are refused by a rule.
        let right: &[&str] = match number {
            0 | 1 => &["ECONNREFUSED"],
            _ => &["EHOSTUNREACH", "EPERM"],
        };
        assert!(
            right.contains(&answer.as_str()),
            "target {number}: {answer}"
        );
    }

    let mut closed: Vec<String> = ["10.0.2.2::9", "169.254.169.254::80", "169.254.1.53::80"]
        .map(|to| format!("udp::{to}"))
        .into();
    closed.extend(hosts.get(2).map(|own| format!("udp::{own}::9")));
    let inside = world.probe("home/Box/probe", &slices(&closed));
    assert!(inside.iter().all(|answer| answer == "EPERM"), "{inside:?}");
    let inside = world.probe("home/Box/probe", &["udp::fd00::1::9"]);
    let ipv6 = inside[0].as_str();
    assert!(ipv6 == "EPERM" || NO_IPV6.contains(&ipv6), "{ipv6}");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn sandboxes_do_not_reach_each_other() {
    let world = world("neighbours");
    world.program("home/Box/a/probe", PROBE);
    world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
    world.ok(&["tag", "@home/Box/a", "own"]);
    world.gate("home/Box/a/gate");
    let mut command = world.crcr(&["run", "@home/Box/a/probe", "--"]);
    command.arg("serve::port::gate");
    let mut server = world.start(command);
    server.until("the listener", || world.exists("home/Box/a/port"));
    let port = world.read("home/Box/a/port");
    let ops = ["127.0.0.1", "10.0.2.100"].map(|host| format!("tcp::{host}::{port}"));
    let ops = slices(&ops);
    assert_eq!(world.probe("home/Box/a/probe", &ops), ["reached"; 2]);
    for other in [
        world.probe("home/Box/probe", &ops),
        world.on_host(&ops[..1]),
    ] {
        let refused = other.iter().all(|answer| answer == "ECONNREFUSED");
        assert!(refused, "{other:?}");
    }
    world.open_gate("home/Box/a/gate");
    assert_eq!(server.finish().code(), 0);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_program_cannot_change_the_rules() {
    let world = world("rules");
    let ops = [
        "run::/usr/sbin/nft::--version",
        "run::/usr/sbin/ip::-V",
        "run::/usr/sbin/nft::flush::ruleset",
        "run::/usr/sbin/nft::delete::table::inet::crcr",
        "run::/usr/sbin/ip::address::add::203.0.113.9/24::dev::lo",
        "run::/usr/sbin/ip::route::add::203.0.113.0/24::dev::lo",
        "udp::10.0.2.2::9",
    ];
    let inside = world.probe("home/Box/probe", &ops);
    assert_eq!(inside[..2], ["ok"; 2]);
    assert_eq!(inside[2..6], ["refused"; 4]);
    assert_eq!(inside[6], "EPERM");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn the_end_of_pasta_is_told_and_programs_go_on() {
    let world = world("pasta");
    world.shell("home/Box/second", "echo > ran");
    world.gate("home/Box/gate");
    world.shell("home/Box/hold", "echo > up; read _ < gate");
    let mut first = world.start(world.crcr(&["run", "--json", "@home/Box/hold"]));
    first.until("the first program", || world.exists("home/Box/up"));
    assert!(!first.out().contains("net_lost"));
    kill(world.pasta().expect("no pasta"), Signal::KILL);
    until(10, "the warning", || first.out().contains("net_lost"));

    let second = world.run(&["run", "--json", "@home/Box/second"]);
    assert_eq!(second.code(), 0, "{}{}", second.out, second.err);
    assert!(second.joined() && second.out.contains("net_lost"));
    assert!(world.exists("home/Box/ran"));
    let without = world.probe("home/Box/probe", &["udp::10.0.2.2::9"]);
    assert!(
        ["ENETUNREACH", "EPERM"].contains(&without[0].as_str()),
        "{without:?}"
    );
    assert!(!first.ended());
    world.open_gate("home/Box/gate");
    let first = first.finish();
    assert_eq!(first.code(), 0);
    assert_eq!(first.out.matches("net_lost").count(), 1, "{}", first.out);
    world.clean();

    let normal = world.run(&["run", "--json", "@home/Box/second"]);
    assert_eq!(normal.code(), 0, "{}{}", normal.out, normal.err);
    assert!(!normal.out.contains("net_lost"), "{}", normal.out);
    world.clean();
}
