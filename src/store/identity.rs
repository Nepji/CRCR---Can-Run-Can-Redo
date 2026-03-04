use crate::error::{Error, Kind, Result};
use crate::names::encode;
use rustix::fs::{AtFlags, StatxFlags, fstatfs, fstatvfs, statx};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::os::fd::{AsRawFd, BorrowedFd};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub ino: String,
    pub btime: String,
    pub fsid: String,
}
impl Identity {
    /// ADR 2.4 and 3.1.
    pub fn read(folder: BorrowedFd<'_>) -> Result<Identity> {
        let link = || encode(format!("/proc/self/fd/{}", folder.as_raw_fd()).as_bytes());
        let failed = |error: Errno| {
            let args = vec![("path", link()), ("reason", error.to_string())];
            Error::new(Kind::Failed, "io_failed", args)
        };
        let f_type = fstatfs(folder).map_err(failed)?.f_type as u64;
        let wanted = StatxFlags::INO | StatxFlags::BTIME;
        let stat = statx(folder, "", AtFlags::EMPTY_PATH, wanted).map_err(failed)?;
        if stat.stx_mask & StatxFlags::BTIME.bits() == 0 {
            let args = vec![("folder", link()), ("type", format!("{f_type:x}"))];
            return Err(Error::new(Kind::Refused, "bad_filesystem", args));
        }
        // btrfs and ext2/3/4; elsewhere the number is not stable (ADR 2.4).
        let fsid = if matches!(f_type, 0x9123_683e | 0xef53) {
            let id = fstatvfs(folder).map_err(failed)?.f_fsid;
            format!("{:08x}{:08x}", id as u32, id >> 32)
        } else {
            String::new()
        };
        Ok(Identity {
            ino: stat.stx_ino.to_string(),
            btime: format!("{}.{:09}", stat.stx_btime.tv_sec, stat.stx_btime.tv_nsec),
            fsid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;
    use std::path::Path;
    use std::process::Command;

    fn stat(args: &[&str], folder: &Path) -> String {
        let out = Command::new("stat")
            .env("LC_ALL", "C")
            .args(args)
            .arg(folder)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn check(folder: &Path) -> Identity {
        let _ = std::fs::remove_dir(folder);
        std::fs::create_dir_all(folder).unwrap();
        let id = Identity::read(std::fs::File::open(folder).unwrap().as_fd()).unwrap();
        assert_eq!(
            format!("{} {}", id.ino, id.btime),
            stat(&["-c", "%i %.9W"], folder)
        );
        let fsid = match stat(&["-f", "-c", "%t"], folder).as_str() {
            "9123683e" | "ef53" => stat(&["-f", "-c", "%i"], folder),
            _ => String::new(),
        };
        // `stat` drops leading zeroes; ours is always 16 digits.
        assert_eq!(
            id.fsid.trim_start_matches('0'),
            fsid.trim_start_matches('0')
        );
        assert!(id.fsid.is_empty() || id.fsid.len() == 16);
        id
    }

    #[test]
    fn matches_stat() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let a = check(&target.join("identity-a"));
        let b = check(&target.join("identity-b"));
        assert_ne!(a.ino, b.ino);
    }

    #[test]
    fn refuses_unknown_field() {
        let json = r#"{"ino":"1","btime":"2.000000000","fsid":"","dev":"3"}"#;
        assert!(serde_json::from_str::<Identity>(json).is_err());
    }
}
