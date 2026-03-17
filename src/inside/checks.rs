//! Measures the sandbox from inside; the keeper compares (ADR 3.5).
use crate::error::{Error, Kind, Result};
use crate::launch::protocol::{Checks, MaskSeen, PinSeen};
use crate::names::decode;
use crate::store::identity::Identity;
use crate::sys;
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, StatVfsMountFlags, openat2};
use rustix::net::{AddressFamily, SocketType, socket};
use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;

fn open(path: &str, how: OFlags) -> Option<OwnedFd> {
    let path = OsString::from_vec(decode(path)?);
    let how = how | OFlags::DIRECTORY | OFlags::CLOEXEC;
    openat2(CWD, path, how, Mode::empty(), ResolveFlags::NO_SYMLINKS).ok()
}

/// (empty, read-only); any failure gives both false.
fn mask(path: &str) -> (bool, bool) {
    let seen = || {
        let folder = open(path, OFlags::RDONLY)?;
        let mut empty = true;
        for entry in Dir::read_from(&folder).ok()? {
            empty &= matches!(entry.ok()?.file_name().to_bytes(), b"." | b"..");
        }
        let flags = rustix::fs::fstatvfs(&folder).ok()?.f_flag;
        Some((empty, flags.contains(StatVfsMountFlags::RDONLY)))
    };
    seen().unwrap_or_default()
}

fn pin(path: &str) -> Option<Identity> {
    Identity::read(open(path, OFlags::PATH)?.as_fd()).ok()
}

/// NoNewPrivs, Seccomp, CapEff, CapPrm, CapBnd of `/proc/self/status`.
fn status(text: &str) -> Option<(u32, u32, u64, u64, u64)> {
    let field = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        Some(line.strip_prefix(':')?.trim())
    };
    let set = |name| u64::from_str_radix(field(name)?, 16).ok();
    Some((
        field("NoNewPrivs")?.parse().ok()?,
        field("Seccomp")?.parse().ok()?,
        set("CapEff")?,
        set("CapPrm")?,
        set("CapBnd")?,
    ))
}

/// Sorted names of `/proc/net/dev`, below its two heading lines.
fn interfaces(text: &str) -> Option<Vec<String>> {
    let name = |line: &str| Some(line.split_once(':')?.0.trim().to_string());
    let mut names: Vec<String> = text.lines().skip(2).map(name).collect::<Option<_>>()?;
    names.sort();
    // Every namespace has `lo`: none at all means the file was not understood.
    (!names.is_empty()).then_some(names)
}

fn read_only(path: &str) -> bool {
    rustix::fs::statvfs(path).is_ok_and(|fs| fs.f_flag.contains(StatVfsMountFlags::RDONLY))
}

pub fn measure(pins: &[String], masks: &[String]) -> Result<Checks> {
    let failed = || {
        let args = vec![("part", "self-check".to_string())];
        Error::new(Kind::Failed, "build_failed", args)
    };
    let proc = |path| std::fs::read_to_string(path).map_err(|error| failed().because(error));
    let (no_new_privs, seccomp, cap_eff, cap_prm, cap_bnd) =
        status(&proc("/proc/self/status")?).ok_or_else(failed)?;
    let interfaces = interfaces(&proc("/proc/net/dev")?).ok_or_else(failed)?;
    let pins = pins.iter().map(|path| PinSeen {
        path: path.clone(),
        identity: pin(path),
    });
    let masks = masks.iter().map(|path| {
        let (empty, read_only) = mask(path);
        MaskSeen {
            path: path.clone(),
            empty,
            read_only,
        }
    });
    Ok(Checks {
        pid: std::process::id(),
        no_new_privs,
        seccomp,
        cap_eff,
        cap_prm,
        cap_bnd,
        root_read_only: read_only("/"),
        etc_read_only: read_only("/etc"),
        vsock_refused: socket(AddressFamily::VSOCK, SocketType::STREAM, None).is_err(),
        pins: pins.collect(),
        masks: masks.collect(),
        interfaces,
        // Last: if it works, the process is no longer what was measured.
        userns_refused: sys::user_namespace_refused(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    #[test]
    fn reads_status() {
        let text = "Name:\tx\nCapInh:\t0\nCapPrm:\t000001ffffffffff\nCapEff:\t0000000000000000\n\
                    CapBnd:\t10\nNoNewPrivs:\t1\nSeccomp:\t2\nSeccomp_filters:\t1\n";
        assert_eq!(status(text), Some((1, 2, 0, 0x1ff_ffff_ffff, 16)));
        assert_eq!(status(&text.replace("NoNewPrivs", "Other")), None);
        assert_eq!(status(&text.replace("CapBnd:\t10", "CapBnd:\tzz")), None);
        assert_eq!(status(""), None);
    }

    #[test]
    fn reads_interfaces() {
        let head = "Inter-|   Receive\n face |bytes\n";
        let of = |body: &str| interfaces(&format!("{head}{body}"));
        assert_eq!(of("    lo: 0 0\n"), Some(vec!["lo".into()]));
        assert_eq!(
            of("  tap0:123 0\n    lo: 0\n"),
            Some(vec!["lo".into(), "tap0".into()])
        );
        assert_eq!(of(""), None);
        assert_eq!(of("garbage\n"), None);
    }

    fn folder(name: &str) -> String {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("checks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        crate::names::encode_path(&folder)
    }

    #[test]
    fn masks_and_pins() {
        let base = folder("seen");
        let at = |name: &str| format!("{base}/{name}");
        std::fs::create_dir(at("empty")).unwrap();
        std::fs::create_dir(at("hidden")).unwrap();
        std::fs::write(at("hidden/.file"), "").unwrap();
        std::fs::write(at("file"), "").unwrap();
        symlink(at("empty"), at("link")).unwrap();

        assert_eq!(mask(&at("empty")), (true, false));
        assert_eq!(mask(&at("hidden")), (false, false));
        for name in ["file", "missing", "link"] {
            assert_eq!(mask(&at(name)), (false, false), "{name}");
        }

        assert!(pin(&at("empty")).is_some());
        for path in [at("missing"), at("link"), at("link/."), at("%zz")] {
            assert_eq!(pin(&path), None, "{path}");
        }

        std::fs::remove_dir_all(base).unwrap();
    }
}
