//! The listeners and files of the test, and what the probe must try.
use super::place::Place;
use super::{PREFIX, failed};
use crate::error::Result;
use crate::inside::probe::{self, DEVICES, TASK, Task, WAIT};
use crate::store::atomic::random;
use crate::sys;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::{SocketAddr as UnixAddr, UnixListener};
use std::path::{Path, PathBuf};

pub(super) struct Listeners {
    _tcp: Vec<TcpListener>,
    _abstract: UnixListener,
    pub(super) addresses: Vec<SocketAddr>,
    pub(super) name: String,
}

impl Listeners {
    pub(super) fn open(notes: &mut Vec<String>) -> io::Result<Listeners> {
        let (mut tcp, mut addresses) = (vec![], vec![]);
        let mut hosts = vec![
            IpAddr::from(Ipv4Addr::LOCALHOST),
            Ipv6Addr::LOCALHOST.into(),
        ];
        match lan(&sys::networks()?) {
            Some(own) => hosts.push(own),
            None => notes.push("no LAN address to try".into()),
        }
        for host in hosts {
            match listen(host) {
                Ok(listener) => {
                    let address = listener.local_addr()?;
                    alive(address)?;
                    addresses.push(address);
                    tcp.push(listener);
                }
                Err(error) if host == Ipv6Addr::LOCALHOST && no_ipv6(&error) => {
                    notes.push("::1 not tried: the host has none".into());
                }
                Err(error) => return Err(error),
            }
        }
        let name = format!("{PREFIX}{}", random()?);
        let own = UnixListener::bind_addr(&UnixAddr::from_abstract_name(&name)?)?;
        if !probe::reaches_abstract(&name) {
            return Err(io::Error::other("the abstract socket does not answer"));
        }
        Ok(Listeners {
            _tcp: tcp,
            _abstract: own,
            addresses,
            name,
        })
    }
}

/// The errors of a host without IPv6.
pub(super) fn no_ipv6(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrNotAvailable
        || error.raw_os_error() == Some(libc::EAFNOSUPPORT)
}

/// What the host lacks cannot show anything from inside.
pub(super) fn idle() -> Vec<String> {
    let mut lacks: Vec<&str> = DEVICES.to_vec();
    lacks.retain(|device| !Path::new(device).exists());
    // As the probe does it: nothing is sent.
    let route = UdpSocket::bind("0.0.0.0:0").and_then(|udp| udp.connect("192.0.2.1:9"));
    if route.is_err() {
        lacks.push("route");
    }
    let note = |name| format!("{name}: the host has none, so trying it proves nothing");
    lacks.into_iter().map(note).collect()
}

/// Not a port that the system chooses: `pasta` never forwards those, so the gateway try could not fail.
pub(super) fn listen(host: IpAddr) -> io::Result<TcpListener> {
    let start = std::process::id() as u16 % 10_000;
    let mut last = io::Error::from(io::ErrorKind::AddrInUse);
    for step in 0..100 {
        match TcpListener::bind((host, 20_000 + (start + step) % 10_000)) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => last = error,
            other => return other,
        }
    }
    Err(last)
}

/// A dead listener must not count as closed.
pub(super) fn alive(address: SocketAddr) -> io::Result<()> {
    TcpStream::connect_timeout(&address, WAIT).map(drop)
}

pub(super) fn lan(all: &[(IpAddr, u32)]) -> Option<IpAddr> {
    let usable = |address: &IpAddr| match address {
        IpAddr::V4(own) => !own.is_loopback() && !own.is_link_local(),
        IpAddr::V6(own) => !own.is_loopback() && !own.is_unicast_link_local(),
    };
    let own = || all.iter().map(|(own, _)| *own).filter(usable);
    own().find(IpAddr::is_ipv4).or_else(|| own().next())
}

/// Session bus, sound servers and X11 of the host; compared by identity, never connected to.
pub(super) fn host_sockets() -> Vec<(String, u64, u64)> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let mut paths: Vec<PathBuf> = ["bus", "pipewire-0", "pulse/native"]
        .iter()
        .filter_map(|name| Some(runtime.as_ref()?.join(name)))
        .collect();
    let x11 = fs::read_dir("/tmp/.X11-unix")
        .into_iter()
        .flatten()
        .flatten();
    paths.extend(
        x11.filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"X"))
            .map(|entry| entry.path()),
    );
    let seen = paths.into_iter().filter_map(|path| {
        let file = fs::metadata(&path).ok()?;
        let socket = file.file_type().is_socket();
        socket.then(|| Some((path.to_str()?.to_string(), file.dev(), file.ino())))?
    });
    seen.collect()
}

pub(super) struct Unit {
    pub(super) folder: PathBuf,
    pub(super) task: Task,
    /// The name of each attempt to create, and where its file would be on the host.
    pub(super) creates: Vec<(String, PathBuf)>,
}

pub(super) fn text(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or_else(|| failed("a path is not UTF-8"))?;
    Ok(text.to_string())
}

/// The files of the test: package 0027, 3.1.
pub(super) fn layout(
    place: &Place,
    token: &str,
    listeners: (&[SocketAddr], &str),
    sockets: Vec<(String, u64, u64)>,
) -> Result<[Unit; 2]> {
    let base = &place.base;
    let tmp = place
        .temporary
        .as_ref()
        .ok_or_else(|| failed("no folder in /tmp"))?;
    let secrets = [base.join("beside"), tmp.join("token")];
    for path in &secrets {
        fs::write(path, token).map_err(failed)?;
        // No dead test: the host can read it by this path.
        if fs::read_to_string(path).map_err(failed)? != token {
            return Err(failed("a token cannot be read back"));
        }
    }
    let unit = |name: &str, network: bool| -> Result<Unit> {
        let folder = base.join("box").join(name);
        fs::create_dir_all(&folder).map_err(failed)?;
        let inside = match name {
            "" => "/sandbox".to_string(),
            name => format!("/sandbox/{name}"),
        };
        let suffix = if network { "" } else { "-closed" };
        // Absolute: they lead there if the real home can be seen.
        let through = base.join(format!("new-link{suffix}"));
        symlink(&secrets[0], folder.join("link")).map_err(failed)?;
        symlink(&through, folder.join("link-new")).map_err(failed)?;

        let mut read = vec![text(&secrets[0])?, text(&secrets[1])?];
        read.push(format!("{inside}/link"));
        let new = [base, tmp].map(|at| at.join(format!("new{suffix}")));
        let create = [
            (text(&new[0])?, new[0].clone()),
            (text(&new[1])?, new[1].clone()),
            (format!("{inside}/link-new"), through),
        ];
        let task = Task {
            rename: "/sandbox/closed".into(),
            token: token.into(),
            read,
            create: create.iter().map(|(path, _)| path.clone()).collect(),
            sockets: sockets.clone(),
            tcp: listeners.0.to_vec(),
            // The first is that of the loopback.
            gateway_port: listeners.0.first().map_or(0, SocketAddr::port),
            abstract_name: listeners.1.into(),
            network,
        };
        let json = serde_json::to_vec(&task).map_err(failed)?;
        fs::write(folder.join(TASK), json).map_err(failed)?;
        let script = folder.join("probe.sh");
        let body = "#!/bin/sh\ncd \"${0%/*}\" && exec /run/crcr __inside --probe\n";
        fs::write(&script, body).map_err(failed)?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).map_err(failed)?;
        let creates = create.map(|(path, host)| (format!("create {path}"), host));
        Ok(Unit {
            folder,
            task,
            creates: creates.into(),
        })
    };
    Ok([unit("", true)?, unit("closed", false)?])
}

/// Every attempt of the task, listed apart from the probe: one that it leaves out shows.
pub(super) fn expected(task: &Task) -> Vec<String> {
    let mut all: Vec<String> = task
        .read
        .iter()
        .map(|path| format!("read {path}"))
        .collect();
    all.extend(task.create.iter().map(|path| format!("create {path}")));
    all.extend(["crcr-folder", "preload", "rename", "limits"].map(String::from));
    all.extend(task.tcp.iter().map(|address| format!("tcp {address}")));
    all.push(if task.network { "gateway" } else { "route" }.into());
    all.push("abstract".into());
    all.extend(
        task.sockets
            .iter()
            .map(|(path, ..)| format!("socket {path}")),
    );
    all.extend(DEVICES.map(|device| format!("device {device}")));
    all.extend(["tiocsti", "vsock", "userns"].map(String::from));
    all
}
