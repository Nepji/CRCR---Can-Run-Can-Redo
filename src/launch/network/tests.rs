use super::*;
use crate::texts::{Lang, text};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

const HEAD: &str =
    "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";

/// As the kernel prints it on this machine.
fn number(address: &str) -> String {
    let address: Ipv4Addr = address.parse().unwrap();
    format!("{:08X}", u32::from_ne_bytes(address.octets()))
}

fn line4(network: &str, mask: &str, flags: &str) -> String {
    let (network, mask) = (number(network), number(mask));
    format!("eth0\t{network}\t00000000\t{flags}\t0\t0\t100\t{mask}\t0\t0\t0     \n")
}

fn line6(network: &str, length: &str, flags: &str) -> String {
    let network = network.parse::<Ipv6Addr>().unwrap().to_bits();
    let none = "0".repeat(32);
    format!(
        "{network:032x} {length} {none} 00 {none} 00000100 00000001 00000000 {flags}     eth0\n"
    )
}

fn at(address: &str, length: u32) -> (IpAddr, u32) {
    (address.parse().unwrap(), length)
}

fn shown(closed: Option<BTreeSet<(IpAddr, u32)>>) -> Vec<String> {
    let closed = closed.unwrap().into_iter();
    closed
        .map(|(own, length)| format!("{own}/{length}"))
        .collect()
}

#[test]
fn the_first_ipv4_name_server() {
    let own = "# nameserver 9.9.9.1\n;nameserver 9.9.9.2\nnameserver\nnameserver 1.2.3\n\
        nameserver 1.2.3.4;--x\nnameservers 9.9.9.3\nnameserver 2001:db8::1\nsearch 9.9.9.4\n\
        nameserver\t127.0.0.53 \nnameserver 9.9.9.5\n";
    let found = names(own);
    let expected = ["--dns-forward", "169.254.1.53", "--dns-host", "127.0.0.53"];
    assert_eq!(found.pasta, expected);
    assert_eq!(found.server, Some(NAMES));
    for own in ["", "nameserver 2001:db8::1\n", "nameserver x\n"] {
        let found = names(own);
        assert!(found.pasta.is_empty() && found.server.is_none(), "{own}");
    }
}

#[test]
fn the_option_in_either_stream() {
    let help = |stdout: &str, stderr: &str| Output {
        status: ExitStatus::from_raw(0),
        stdout: stdout.into(),
        stderr: stderr.into(),
    };
    let new = "  --dns-forward ADDR\n  --dns-host ADDR\n";
    assert!(knows_dns_host(&help(new, "")));
    assert!(knows_dns_host(&help("", new)));
    assert!(!knows_dns_host(&help("  --dns-forward ADDR\n", "")));
}

#[test]
fn addresses_and_networks_of_the_host() {
    let addresses = [
        at("127.0.0.1", 8),
        at("203.0.113.77", 25),
        at("198.51.100.1", 32),
        at("1.2.3.4", 0),
        at("2001:db8:7::5", 64),
    ];
    let expected = [
        "1.2.3.4/32",
        "127.0.0.0/8",
        "127.0.0.1/32",
        "198.51.100.1/32",
        "203.0.113.0/25",
        "203.0.113.77/32",
        "2001:db8:7::/64",
        "2001:db8:7::5/128",
    ];
    assert_eq!(shown(closed(&addresses, "", "")), expected);
    assert_eq!(closed(&[at("1.2.3.4", 33)], "", ""), None);
    assert_eq!(closed(&[at("::1", 129)], "", ""), None);
}

#[test]
fn routes_without_a_gateway() {
    let route = [
        HEAD.into(),
        line4("0.0.0.0", "0.0.0.0", "0003"),
        line4("0.0.0.0", "128.0.0.0", "0001"),
        line4("128.0.0.0", "128.0.0.0", "0001"),
        line4("8.0.0.0", "254.0.0.0", "0001"),
        line4("9.0.0.0", "255.0.0.0", "0001"),
        line4("203.0.113.0", "255.255.255.0", "0001"),
        line4("198.51.100.0", "255.255.255.0", "0003"),
        line4("192.0.2.9", "255.255.255.255", "0005"),
    ];
    let ipv6_route = [
        line6("::", "00", "00000001"),
        line6("2000::", "03", "00000001"),
        line6("2400::", "0f", "00000001"),
        line6("2600::", "10", "00000001"),
        line6("2001:db8:7::", "40", "00400001"),
        line6("2001:db8:8::", "40", "00000003"),
        line6("2001:db8:7::5", "80", "80200001"),
    ];
    let expected = [
        "9.0.0.0/8",
        "192.0.2.9/32",
        "203.0.113.0/24",
        "2001:db8:7::/64",
        "2001:db8:7::5/128",
        "2600::/16",
    ];
    let closed = closed(&[], &route.concat(), &ipv6_route.concat());
    assert_eq!(shown(closed), expected);
}

#[test]
#[cfg(target_endian = "little")]
fn byte_order_of_a_real_line() {
    let line = "wlan0\t007100CB\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n";
    let route = format!("{HEAD}{line}");
    assert_eq!(shown(closed(&[], &route, "")), ["203.0.113.0/24"]);
}

#[test]
fn a_line_that_cannot_be_read_refuses() {
    let good = line4("203.0.113.0", "255.255.255.0", "0001");
    let (network, mask) = (number("203.0.113.0"), number("255.255.255.0"));
    // A gateway does not excuse the rest of the line.
    let gateway = line4("203.0.113.0", "255.0.255.0", "0003");
    let bad = [
        "\n".into(),
        "eth0\n".into(),
        good.replace("eth0", ""),
        good.replace("eth0", "eth0 x"),
        good.replace(&network, "+07100CB"),
        good.replace(&network, "0x7100CB"),
        good.replace(&network, "7100CB"),
        good.replace(&network, "00007100CB"),
        good.replace(&network, "007100CG"),
        good.replace("0001", "1"),
        good.replace("0001", "000x"),
        good.replace(&mask, &number("255.0.255.0")),
        good.replace(&mask, &number("0.0.0.255")),
        good[..good.len() / 2].into(),
        gateway,
    ];
    for bad in bad {
        for route in [format!("{HEAD}{bad}{good}"), format!("{HEAD}{good}{bad}")] {
            assert_eq!(closed(&[], &route, ""), None, "{bad:?}");
        }
    }
    assert_eq!(closed(&[], &good, ""), None, "no heading");

    let good = line6("2001:db8:7::", "40", "00000001");
    let bad = [
        "\n".into(),
        "x\n".into(),
        good.replace("eth0", ""),
        good.replace("eth0", "eth0 x"),
        good.replacen("2001", "+001", 1),
        good.replacen("2001", "201", 1),
        good.replacen("2001", "é01", 1),
        good.replacen(" 40 ", " 81 ", 1),
        good.replacen(" 40 ", " ff ", 1),
        good.replacen(" 40 ", " 4 ", 1),
        good.replacen(" 40 ", " +4 ", 1),
        good.replace(" 00000001     eth0", " 1     eth0"),
        good[..good.len() / 2].into(),
    ];
    for bad in bad {
        for route in [format!("{bad}{good}"), format!("{good}{bad}")] {
            assert_eq!(closed(&[], "", &route), None, "{bad:?}");
        }
    }
}

/// The elements of a set in the finished rules.
fn elements(rules: &str, set: &str) -> Vec<String> {
    let after = rules.split_once(&format!("set {set} ")).unwrap().1;
    let (_, after) = after.split_once("elements = {").unwrap();
    let all = after.split_once('}').unwrap().0;
    all.split(',').map(|one| one.trim().into()).collect()
}

fn parsed(element: &str) -> (IpAddr, u32) {
    let (address, length) = element.split_once('/').unwrap();
    at(address, length.parse().unwrap())
}

#[test]
fn places_of_the_rules() {
    let empty = rules(None, &BTreeSet::new());
    let host = [at("9.0.0.0", 8), at("203.0.113.77", 32), at("2600::", 16)];
    let full = rules(Some(NAMES), &host.into());
    for rules in [&empty, &full] {
        for place in ["{HOST4}", "{HOST6}", "{DNS}"] {
            assert!(!rules.contains(place), "{place}");
        }
    }
    let own = |set| elements(&full, set).split_off(elements(&empty, set).len());
    assert_eq!(own("closed4"), ["9.0.0.0/8", "203.0.113.77/32"]);
    let expected = ["64:ff9b::900:0/104", "64:ff9b::cb00:714d/128", "2600::/16"];
    assert_eq!(own("closed6"), expected);
    let dns = "ip daddr 169.254.1.53 meta l4proto { tcp, udp } th dport 53 accept";
    assert_eq!(full.matches(dns).count(), 1);
    assert!(!empty.contains("dport"));
}

/// An IPv4 range added to `closed4` alone would stay open through NAT64.
#[test]
fn nat64_covers_every_closed_ipv4_range() {
    let rules = rules(None, &BTreeSet::new());
    let closed6 = elements(&rules, "closed6");
    let closed6: Vec<_> = closed6.iter().map(|one| parsed(one)).collect();
    for own in elements(&rules, "closed4").iter().map(|one| parsed(one)) {
        let IpAddr::V4(address) = own.0 else {
            panic!("{own:?}")
        };
        let prefix = "64:ff9b::".parse::<Ipv6Addr>().unwrap().to_bits();
        let nat64 = Ipv6Addr::from_bits(prefix | u128::from(address.to_bits()));
        assert!(closed6.contains(&(nat64.into(), 96 + own.1)), "{own:?}");
    }
    for whole in [
        at("64:ff9b:1::", 48),
        at("2002::", 16),
        at("2001::", 32),
        at("::", 96),
    ] {
        assert!(closed6.contains(&whole), "{whole:?}");
    }
    assert!(!closed6.contains(&at("64:ff9b::", 96)));
}

#[test]
fn refusal_names_reason_and_folder() {
    let error = failed("/a%25b", "nft not found");
    assert_eq!((error.code, error.kind), ("net_failed", Kind::System));
    let text = text(Lang::En, error.code, &error.args);
    assert!(
        text.contains("nft not found") && text.contains("'/a%b'"),
        "{text}"
    );
}
