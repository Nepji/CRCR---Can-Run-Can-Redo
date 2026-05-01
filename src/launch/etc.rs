//! The `/etc` of a launch: an allowlist of the host's, and generated files (ADR 3.7).

use super::args::{Bwrap, Host};
use crate::error::Result;
use crate::names::encode_path;
use crate::policy::forbidden::io_failed;
use rustix::fs::{MemfdFlags, memfd_create};
use rustix::io::Errno;
use std::fs::File;
use std::io::{self, ErrorKind, Seek, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const WHOLE: [&str; 11] = [
    "ld.so.cache",
    "ld.so.conf",
    "ld.so.conf.d",
    "alternatives",
    "fonts",
    "localtime",
    "mime.types",
    "protocols",
    "services",
    "gai.conf",
    "crypto-policies",
];
const CERTIFICATES: [&str; 8] = [
    "ssl/certs",
    "ssl/cert.pem",
    "ssl/openssl.cnf",
    "pki/tls/certs",
    "pki/tls/cert.pem",
    "pki/tls/openssl.cnf",
    "pki/ca-trust/extracted",
    "ca-certificates/extracted",
];
/// Bound file by file: some of them may name NVIDIA.
const FILES: [&str; 5] = ["drirc", "vulkan", "glvnd", "alsa", "asound.conf"];

/// Adds the `/etc` allowlist and the generated files.
pub(super) fn add(
    bwrap: &mut Bwrap,
    host: &Host,
    machine_id: &str,
    resolv_conf: &str,
) -> Result<()> {
    let names = WHOLE.map(|name| (name, false)).into_iter();
    for (name, certificates) in names.chain(CERTIFICATES.map(|name| (name, true))) {
        if let Some(real) = resolved(host, Path::new(name), certificates)? {
            bind(bwrap, &real, Path::new(name));
        }
    }
    for name in FILES {
        files(bwrap, host, Path::new(name), 0)?;
    }
    let (uid, gid) = (host.uid, host.gid);
    for (name, text) in [
        (
            "passwd",
            format!(
                "user:x:{uid}:{gid}:user:/home/user:/bin/sh\nnobody:x:65534:65534:nobody:/:/usr/sbin/nologin\n"
            ),
        ),
        ("group", format!("user:x:{gid}:\nnobody:x:65534:\n")),
        (
            "nsswitch.conf",
            "passwd: files\ngroup: files\nhosts: files dns\n".into(),
        ),
        ("hosts", "127.0.0.1 localhost crcr\n::1 localhost\n".into()),
        ("host.conf", "multi on\n".into()),
        ("machine-id", format!("{machine_id}\n")),
        ("resolv.conf", resolv_conf.into()),
    ] {
        let place = format!("/etc/{name}");
        let file = memfd(name, &text).map_err(|error| io_failed(Path::new(&place), error))?;
        bwrap.add(&["--perms", "0444"]);
        bwrap.give("--ro-bind-data", file, &place);
    }
    Ok(())
}

fn bind(bwrap: &mut Bwrap, real: &Path, name: &Path) {
    let place = encode_path(&Path::new("/etc").join(name));
    bwrap.add(&["--ro-bind", &encode_path(real), &place]);
}

/// Every regular file, at most two levels down; `level` is that of `name`.
fn files(bwrap: &mut Bwrap, host: &Host, name: &Path, level: u8) -> Result<()> {
    if nvidia(name) {
        return Ok(());
    }
    let Some(real) = resolved(host, name, false)?.filter(|real| !nvidia(real)) else {
        return Ok(());
    };
    let folder = on_disk(host, &real);
    if !folder.is_dir() {
        bind(bwrap, &real, name);
        return Ok(());
    }
    if level == 2 {
        return Ok(());
    }
    let failed = |error| io_failed(&folder, error);
    let entries = std::fs::read_dir(&folder).map_err(failed)?;
    let names = entries.map(|entry| Ok(entry?.file_name()));
    let mut names = names.collect::<io::Result<Vec<_>>>().map_err(failed)?;
    names.sort();
    for below in names {
        files(bwrap, host, &name.join(below), level + 1)?;
    }
    Ok(())
}

pub(super) fn nvidia(path: &Path) -> bool {
    let name = path.as_os_str().as_bytes().to_ascii_lowercase();
    name.windows(6).any(|part| part == b"nvidia")
}

pub(super) fn missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
        || Errno::from_io_error(error) == Some(Errno::LOOP)
}

fn on_disk(host: &Host, path: &Path) -> PathBuf {
    host.base.join(path.strip_prefix("/").unwrap_or(path))
}

/// Where `/etc/NAME` really is; None if it is missing or must not be shown.
fn resolved(host: &Host, name: &Path, certificates: bool) -> Result<Option<PathBuf>> {
    let path = host.base.join("etc").join(name);
    let found = std::fs::canonicalize(&path).and_then(|real| Ok((real.metadata()?, real)));
    let (kind, disk) = match found {
        Ok((meta, real)) => (meta.file_type(), real),
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(io_failed(&path, error)),
    };
    let Ok(real) = disk
        .strip_prefix(&host.base)
        .map(|p| Path::new("/").join(p))
    else {
        return Ok(None);
    };
    let below = |zone: &str| real.starts_with(zone) && real != Path::new(zone);
    let zone = below("/etc")
        || below("/usr")
        || certificates && real.starts_with("/var/lib/ca-certificates");
    let private =
        real.iter().any(|part| part == "private") || kind.is_dir() && holds_private(&disk)?;
    let fits = zone && !private && (kind.is_dir() || kind.is_file());
    Ok(fits.then_some(real))
}

fn holds_private(folder: &Path) -> Result<bool> {
    let path = folder.join("private");
    match path.symlink_metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        other => other.map(|_| true).map_err(|error| io_failed(&path, error)),
    }
}

pub(super) fn memfd(name: &str, text: &str) -> io::Result<OwnedFd> {
    let mut file = File::from(memfd_create(name, MemfdFlags::CLOEXEC)?);
    file.write_all(text.as_bytes())?;
    file.rewind()?;
    Ok(file.into())
}

#[cfg(test)]
mod tests;
