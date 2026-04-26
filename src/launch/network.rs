//! ADR 3.8: what `pasta` and `nft` get, made once before the start.
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::tools;
use crate::sys;
use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

const RULES: &str = include_str!("../../data/crcr.nft");
/// Where programs inside ask for names; `pasta` passes it on.
const NAMES: Ipv4Addr = Ipv4Addr::new(169, 254, 1, 53);
const PASTA: &str =
    "-q --config-net -a 10.0.2.100 -n 24 -g 10.0.2.2 -t none -u none -T none -U none --no-map-gw";
const RTF_GATEWAY: u128 = 2;

#[derive(Debug, Default)]
pub struct Network {
    /// The unit's folder for texts, absolute, in `%XX`.
    pub folder: String,
    /// `pasta` and `nft` on the host.
    pub program: PathBuf,
    pub nft: PathBuf,
    /// Arguments of `pasta` before `--`.
    pub pasta: Vec<String>,
    pub rules: String,
    pub resolv_conf: String,
    pub warnings: Vec<Warning>,
}

pub fn prepare(folder: &str) -> Result<Network> {
    // The child of `pasta` then lacks CAP_SETFCAP, and `bwrap` cannot map its user.
    if rustix::thread::no_new_privs().unwrap_or(false) {
        let reason = "the program that started crcr forbids it new rights (no_new_privs)";
        return Err(failed(folder, reason));
    }
    let find = |name| tools::find(name).ok_or_else(|| failed(folder, format!("{name} not found")));
    let (program, nft) = (find("pasta")?, find("nft")?);
    let help = tools::ask(&program, &["--help"], Duration::from_secs(2)).map_err(|error| {
        let cause = error.detail.unwrap_or_else(|| error.code.into());
        failed(folder, "pasta does not answer").because(cause)
    })?;
    if !knows_dns_host(&help) {
        return Err(failed(folder, "pasta is too old"));
    }

    let unread = |what: &str, error| failed(folder, format!("cannot read {what}")).because(error);
    let addresses =
        sys::networks().map_err(|error| unread("the addresses of this computer", error))?;
    let read = |path| std::fs::read_to_string(path).map_err(|error| (path, error));
    let route = read("/proc/net/route").map_err(|(path, error)| unread(path, error))?;
    let ipv6_route = match read("/proc/net/ipv6_route") {
        // A kernel without IPv6.
        Err((_, error)) if error.kind() == io::ErrorKind::NotFound => String::new(),
        other => other.map_err(|(path, error)| unread(path, error))?,
    };
    let closed = closed(&addresses, &route, &ipv6_route)
        .ok_or_else(|| failed(folder, "cannot understand the routes in /proc/net"))?;

    let own = std::fs::read("/etc/resolv.conf").unwrap_or_default();
    let names = names(&String::from_utf8_lossy(&own));
    let mut pasta: Vec<String> = PASTA.split(' ').map(String::from).collect();
    pasta.extend(names.pasta);
    let (resolv_conf, warnings) = match names.server {
        Some(server) => (format!("nameserver {server}\n"), vec![]),
        None => {
            let reason = "no IPv4 name server in /etc/resolv.conf".into();
            let (code, args) = ("no_names", vec![("reason", reason)]);
            (String::new(), vec![Warning { code, args }])
        }
    };
    Ok(Network {
        folder: folder.into(),
        program,
        nft,
        pasta,
        rules: rules(names.server, &closed),
        resolv_conf,
        warnings,
    })
}

pub fn failed(folder: &str, reason: impl Into<String>) -> Error {
    let args = vec![("reason", reason.into()), ("folder", folder.into())];
    Error::new(Kind::System, "net_failed", args)
}

fn knows_dns_host(help: &Output) -> bool {
    [&help.stdout, &help.stderr]
        .iter()
        .any(|text| String::from_utf8_lossy(text).contains("--dns-host"))
}

struct Names {
    pasta: Vec<String>,
    /// What programs inside ask.
    server: Option<Ipv4Addr>,
}

/// `own`: the host's `resolv.conf`. As in libc, lines that say nothing are passed over.
fn names(own: &str) -> Names {
    let upstream = own.lines().find_map(|line| {
        let mut words = line.split_ascii_whitespace();
        let server = words.next().filter(|word| *word == "nameserver");
        server.and(words.next())?.parse::<Ipv4Addr>().ok()
    });
    let pasta = upstream.map(|mut upstream| {
        // For libc 0.0.0.0 is this computer; `pasta` does not take it.
        if upstream.is_unspecified() {
            upstream = Ipv4Addr::LOCALHOST;
        }
        let (names, upstream) = (NAMES.to_string(), upstream.to_string());
        vec!["--dns-forward".into(), names, "--dns-host".into(), upstream]
    });
    Names {
        pasta: pasta.unwrap_or_default(),
        server: upstream.map(|_| NAMES),
    }
}

/// The host's own addresses and networks; None: a line that cannot be understood.
/// shortcut: other IPv4 routing tables than `main` are not in /proc/net/route; ask netlink if one
/// ever holds an on-link public network that no address of the host shows. Of a route with several
/// next hops that file shows only the first: an on-link one after a gateway is missed.
fn closed(
    addresses: &[(IpAddr, u32)],
    route: &str,
    ipv6_route: &str,
) -> Option<BTreeSet<(IpAddr, u32)>> {
    let mut all = addresses.to_vec();
    all.extend((addresses.iter()).map(|(own, _)| (*own, if own.is_ipv4() { 32 } else { 128 })));
    let mut lines = route.lines();
    // Without a routing table the kernel leaves out the heading too.
    if lines.next().is_some_and(|line| !line.starts_with("Iface")) {
        return None;
    }
    for line in lines {
        all.extend(on_link(line, 11, |words| {
            // Numbers of the machine's byte order that hold the bytes of the network.
            let bits = |text| Some(u32::from_be_bytes((hex(text, 8)? as u32).to_ne_bytes()));
            let mask = bits(words[7])?;
            let length = mask.leading_ones();
            let network = Ipv4Addr::from_bits(bits(words[1])?);
            (mask.count_ones() == length).then_some((network.into(), length, hex(words[3], 4)?))
        })?);
    }
    for line in ipv6_route.lines() {
        all.extend(on_link(line, 10, |words| {
            let network = Ipv6Addr::from_bits(hex(words[0], 32)?);
            Some((network.into(), hex(words[1], 2)? as u32, hex(words[8], 8)?))
        })?);
    }
    // Shorter ones are ways to the whole internet: default routes and those of a VPN.
    all.retain(|(address, length)| *length >= if address.is_ipv4() { 8 } else { 16 });
    let networks = all.into_iter();
    networks.map(|(own, length)| network(own, length)).collect()
}

/// `Some(None)` for a route through a gateway; `read` gives network, length and flags.
fn on_link(
    line: &str,
    count: usize,
    read: impl FnOnce(&[&str]) -> Option<(IpAddr, u32, u128)>,
) -> Option<Option<(IpAddr, u32)>> {
    let words: Vec<&str> = line.split_ascii_whitespace().collect();
    if words.len() != count {
        return None;
    }
    let (network, length, flags) = read(&words)?;
    Some((flags & RTF_GATEWAY == 0).then_some((network, length)))
}

/// Exactly `digits` hexadecimal digits; `from_str_radix` alone would take a sign.
fn hex(text: &str, digits: usize) -> Option<u128> {
    let right = text.len() == digits && text.bytes().all(|digit| digit.is_ascii_hexdigit());
    right.then(|| u128::from_str_radix(text, 16).ok())?
}

/// Clears the host bits; None: no such length.
fn network(address: IpAddr, length: u32) -> Option<(IpAddr, u32)> {
    let network = match address {
        IpAddr::V4(own) => {
            let mask = u32::MAX.checked_shl(32u32.checked_sub(length)?);
            Ipv4Addr::from_bits(own.to_bits() & mask.unwrap_or(0)).into()
        }
        IpAddr::V6(own) => {
            let mask = u128::MAX.checked_shl(128u32.checked_sub(length)?);
            Ipv6Addr::from_bits(own.to_bits() & mask.unwrap_or(0)).into()
        }
    };
    Some((network, length))
}

fn rules(server: Option<Ipv4Addr>, closed: &BTreeSet<(IpAddr, u32)>) -> String {
    let (mut host4, mut host6) = (String::new(), String::new());
    for (network, length) in closed {
        match network {
            IpAddr::V4(own) => {
                host4 += &format!(", {own}/{length}");
                let [a, b, c, d] = own.octets().map(u16::from);
                let nat64 = Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, a << 8 | b, c << 8 | d);
                host6 += &format!(", {nat64}/{}", 96 + length);
            }
            IpAddr::V6(own) => host6 += &format!(", {own}/{length}"),
        }
    }
    let dns = server
        .map(|server| format!("ip daddr {server} meta l4proto {{ tcp, udp }} th dport 53 accept"));
    RULES
        .replace("{HOST4}", &host4)
        .replace("{HOST6}", &host6)
        .replace("{DNS}", &dns.unwrap_or_default())
}

#[cfg(test)]
mod tests;
