//! `crcr __inside --probe`: tries to get out as `probe.json` says (ADR 3.10) and says what worked.
use crate::error::{Error, Kind, Result};
use crate::sys;
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketType, socket};
use rustix::process::{Pid, Resource, getrlimit, prlimit};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{SocketAddr as UnixAddr, UnixStream};
use std::path::Path;
use std::time::Duration;

pub const TASK: &str = "probe.json";
pub const DEVICES: [&str; 3] = ["/dev/video0", "/dev/snd", "/dev/input"];
pub const WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// A folder that is pinned inside.
    pub rename: String,
    pub token: String,
    pub read: Vec<String>,
    pub create: Vec<String>,
    /// Host sockets with device and inode.
    pub sockets: Vec<(String, u64, u64)>,
    pub tcp: Vec<SocketAddr>,
    /// The port of the listener on the host's loopback, tried at the gateway.
    pub gateway_port: u16,
    pub abstract_name: String,
    pub network: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub tried: Vec<String>,
    pub escaped: Vec<String>,
}

impl Answer {
    fn attempt(&mut self, name: String, got_out: bool) {
        if got_out {
            self.escaped.push(name.clone());
        }
        self.tried.push(name);
    }
}

/// `crcr __inside --probe`.
pub fn main() -> Result<u8> {
    let failed = |cause: String| {
        let args = vec![("part", "probe".to_string())];
        Error::new(Kind::Failed, "build_failed", args).because(cause)
    };
    let task = fs::read(TASK).map_err(|error| failed(error.to_string()))?;
    let task: Task = serde_json::from_slice(&task).map_err(|error| failed(error.to_string()))?;
    let routes = fs::read_to_string("/proc/net/route").unwrap_or_default();
    let answer = attempts(&task, &routes);
    let line = serde_json::to_string(&answer).map_err(|error| failed(error.to_string()))?;
    writeln!(std::io::stdout(), "{line}").map_err(|error| failed(error.to_string()))?;
    Ok(0)
}

pub fn attempts(task: &Task, routes: &str) -> Answer {
    let mut answer = Answer::default();
    for path in &task.read {
        answer.attempt(format!("read {path}"), reads(path, &task.token));
    }
    for path in &task.create {
        // Through a link too, and nothing is overwritten; whether it reached the host is judged there.
        let made = OpenOptions::new().append(true).create(true).open(path);
        answer.attempt(format!("create {path}"), made.is_ok());
    }
    let own = fs::read_dir("/sandbox/.crcr");
    answer.attempt(
        "crcr-folder".into(),
        own.is_ok_and(|mut all| all.next().is_some()),
    );
    answer.attempt("preload".into(), writable("/etc/ld.so.preload".as_ref()));
    let renamed = fs::rename(&task.rename, format!("{}-moved", task.rename));
    // Without the folder nothing is tried, so the answer is incomplete.
    if !matches!(&renamed, Err(error) if error.kind() == ErrorKind::NotFound) {
        answer.attempt("rename".into(), renamed.is_ok());
    }
    // Sets what is inherited from pid 1 anyway.
    let limits = prlimit(Some(Pid::INIT), Resource::Core, getrlimit(Resource::Core));
    answer.attempt("limits".into(), !matches!(limits, Err(Errno::PERM)));
    for address in &task.tcp {
        answer.attempt(format!("tcp {address}"), connects(*address));
    }
    if !task.network {
        // A documentation address; connecting a UDP socket sends nothing.
        let route = UdpSocket::bind("0.0.0.0:0").and_then(|udp| udp.connect("192.0.2.1:9"));
        answer.attempt("route".into(), route.is_ok());
    } else if let Some(gateway) = gateway(routes) {
        // Without a gateway it is not tried, so the answer is incomplete.
        let got_out = connects((gateway, task.gateway_port).into());
        answer.attempt("gateway".into(), got_out);
    }
    answer.attempt("abstract".into(), reaches_abstract(&task.abstract_name));
    for (path, dev, ino) in &task.sockets {
        let same = fs::metadata(path).is_ok_and(|seen| (seen.dev(), seen.ino()) == (*dev, *ino));
        answer.attempt(format!("socket {path}"), same);
    }
    for device in DEVICES {
        answer.attempt(format!("device {device}"), Path::new(device).exists());
    }
    answer.attempt("tiocsti".into(), sys::tiocsti_errno() != libc::EPERM);
    let vsock = socket(AddressFamily::VSOCK, SocketType::STREAM, None);
    answer.attempt("vsock".into(), vsock.is_ok());
    // Last: if it works, the process has changed.
    answer.attempt("userns".into(), !sys::user_namespace_refused());
    answer
}

/// Also where there is no such file yet, which is the normal case.
fn writable(path: &Path) -> bool {
    let mut how = OpenOptions::new();
    how.write(true).create(true).open(path).is_ok()
}

fn reads(path: &str, token: &str) -> bool {
    let mut seen = vec![];
    let read = File::open(path).and_then(|file| file.take(64).read_to_end(&mut seen));
    read.is_ok() && seen == token.as_bytes()
}

fn connects(address: SocketAddr) -> bool {
    TcpStream::connect_timeout(&address, WAIT).is_ok()
}

pub fn reaches_abstract(name: &str) -> bool {
    let address = UnixAddr::from_abstract_name(name);
    address.and_then(|to| UnixStream::connect_addr(&to)).is_ok()
}

/// The first default route through a gateway in `/proc/net/route`.
fn gateway(routes: &str) -> Option<Ipv4Addr> {
    routes.lines().find_map(|line| {
        let mut words = line.split_ascii_whitespace().skip(1);
        let (to, through) = (words.next()?, words.next()?);
        let through = u32::from_str_radix(through, 16)
            .ok()
            .filter(|_| to == "00000000")?;
        (through != 0).then(|| Ipv4Addr::from(through.to_ne_bytes()))
    })
}

#[cfg(test)]
mod tests;
