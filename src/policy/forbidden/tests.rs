//! Every test works only below its own `target/<area>/<name>-<pid>/`, home folder included.

use super::*;
use rustix::fs::{CWD, FileType, Mode, mknodat};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::mpsc;
use std::time::Duration;

mod links;
mod own;
mod places;
mod sandboxed;

pub(crate) struct Tmp(PathBuf);

impl Tmp {
    pub(crate) fn new(area: &str, name: &str) -> Tmp {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(area)
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Tmp(fs::canonicalize(dir).unwrap())
    }

    pub(crate) fn at(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }

    pub(crate) fn folder(&self, path: impl AsRef<Path>) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub(crate) fn file(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    pub(crate) fn link(&self, to: impl AsRef<Path>, path: impl AsRef<Path>) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(to, &path).unwrap();
        path
    }

    pub(crate) fn node(&self, path: impl AsRef<Path>, kind: FileType) -> PathBuf {
        let path = self.at(path);
        mknodat(CWD, &path, kind, Mode::from_raw_mode(0o600), 0).unwrap();
        path
    }

    /// A home folder inside the test folder and nothing else.
    pub(crate) fn host(&self) -> Host {
        Host {
            home: Some(self.folder("home")),
            ..Host::default()
        }
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Fails instead of hanging.
pub(crate) fn quick<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || send.send(work()));
    receive.recv_timeout(Duration::from_secs(1)).unwrap()
}

/// The text of the error leaves no place open but `open`.
pub(crate) fn told(error: &Error, open: &str) {
    let text = crate::texts::text(crate::texts::Lang::En, error.code, &error.args);
    assert!(!text.replace(open, "").contains('{'), "{text}");
}

pub(crate) fn arg<'a>(error: &'a Error, name: &str) -> &'a str {
    let found = error.args.iter().find(|(place, _)| *place == name);
    &found.unwrap_or_else(|| panic!("{name}: {error:?}")).1
}

pub(crate) fn code<T>(result: Result<T>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(error) => {
            told(&error, "\0");
            error.code
        }
    }
}

fn go(target: &Path, purpose: Purpose, root: Option<&Path>, host: &Host) -> Result<PathBuf> {
    check_in(target, purpose, root, host, || {})
}

/// `-` for a success, else the number of the rule in the reason.
fn rule_of(reason: &str) -> char {
    [
        ("crcr keeps its settings there: /", '1'),
        ("it belongs to a sandbox: /", '2'),
        ("it contains a sandbox: /", '2'),
        (
            "it is a hidden entry of your home folder, or contains one: /",
            '3',
        ),
        ("it is a system folder, or contains one: /", '4'),
        ("it is neither a file nor a folder", '5'),
        ("this computer starts programs from there: /", '6'),
        ("crcr itself lies there: /", '7'),
    ]
    .iter()
    .find(|(start, _)| reason.starts_with(start))
    .unwrap_or_else(|| panic!("{reason}"))
    .1
}

const ALL: [Purpose; 4] = [
    Purpose::Read,
    Purpose::Write,
    Purpose::TakeOut,
    Purpose::SandboxRoot,
];

/// One sign per purpose; `n` is `nested_root`, `f` is `not_a_folder`.
fn signs(target: &Path, host: &Host) -> String {
    ALL.iter()
        .map(|&purpose| match go(target, purpose, None, host) {
            Ok(_) => '-',
            Err(error) => {
                told(&error, "\0");
                match error.code {
                    "nested_root" => 'n',
                    "not_a_folder" => 'f',
                    "bad_place" | "target_forbidden" => rule_of(arg(&error, "reason")),
                    other => panic!("{other}: {error:?}"),
                }
            }
        })
        .collect()
}

#[test]
fn pure_table() {
    let host = Host {
        data: Some("/data/ann".into()),
        path: Some("/opt/tools/bin::rel/bin:/usr/bin".into()),
        ..Host::default()
    };
    let signs = |target: &str, kind| -> String {
        ALL.iter()
            .map(|&purpose| {
                let places = fixed(&host, Path::new("/home/ann"), purpose);
                verdict(Path::new(target), kind, purpose, &places).map_or('-', |r| rule_of(&r))
            })
            .collect()
    };
    let mut table: Vec<(String, &str)> = Vec::new();
    for place in ["/dev", "/proc", "/sys", "/etc", "/boot", "/usr"] {
        for end in ["", "/x", "/x/y"] {
            table.push((format!("{place}{end}"), "4444"));
        }
        table.push((format!("{place}x"), "----"));
    }
    for (paths, signs) in [
        ("/home/ann/.config/crcr /home/ann/.config/crcr/x", "1111"),
        ("/home/ann/.config/crcr/x/y /home/ann/.config", "1111"),
        ("/home/ann /home /", "1111"),
        ("/data/ann /data/ann/x /data/ann/x/y /data", "3333"),
        ("/data/annx /etcetera /home/annx /home/ann/Games", "----"),
        ("/run /run/user/1000/bus /run/media /run/media/ann", "4444"),
        ("/run/media/ann/Disk /run/media/ann/Disk/x/y /runx", "----"),
        ("/tmp /tmp/.X11-unix /tmp/.X11-unix/X0", "4444"),
        ("/var /var/tmp /var/tmp/.x", "4444"),
        ("/tmp/x /tmp/x/.y /var/tmp/x", "44--"),
        ("/tmpx /var/lib /var/home/ann/Games", "----"),
        ("/home/ann/bin /home/ann/bin/x /home/ann/bin/x/y", "-6-6"),
        ("/opt/tools/bin /opt/tools/bin/x /opt/tools /opt", "-6-6"),
        ("/home/ann/binary /opt/tools/binx /rel/bin", "----"),
        ("/home/ann/Desktop /home/ann/Templates", "-6-6"),
        ("/home/ann/Desktop/Work /home/ann/Desktop/Work/x", "----"),
    ] {
        table.extend(paths.split(' ').map(|path| (path.to_string(), signs)));
    }
    for (path, expected) in &table {
        assert_eq!(signs(path, Type::Folder), *expected, "{path}");
    }
    for (path, expected) in [
        ("/home/ann/Desktop/a.desktop", "-6-6"),
        ("/home/ann/Templates/a", "-6-6"),
        ("/home/ann/Desktop/Work/a", "----"),
        ("/home/ann/a", "----"),
    ] {
        assert_eq!(signs(path, Type::File), expected, "{path}");
    }
    assert_eq!(signs("/home/ann/a", Type::Other), "5555");
}

#[test]
fn home_below_var() {
    let home = Path::new("/var/home/ann");
    for purpose in ALL {
        let places = fixed(&Host::default(), home, purpose);
        let target = Path::new("/var/home/ann/Games");
        assert_eq!(verdict(target, Type::Folder, purpose, &places), None);
        assert!(verdict(Path::new("/var/home"), Type::Folder, purpose, &places).is_some());
    }
}

#[test]
fn reason_names_the_place() {
    let tmp = Tmp::new("policy-tests", "reason");
    let host = tmp.host();
    let target = tmp.folder("home/.a\nb/x");
    let error = go(&target, Purpose::Read, None, &host).unwrap_err();
    let place = encode_path(&tmp.at("home/.a\nb"));
    assert!(place.ends_with(".a%0Ab"));
    assert!(arg(&error, "reason").ends_with(&format!(": {place}")));
    assert_eq!(arg(&error, "path"), encode_path(&target));
}
