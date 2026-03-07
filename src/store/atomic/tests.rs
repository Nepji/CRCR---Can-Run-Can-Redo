use super::*;
use rustix::fs::mknodat;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// A fresh folder of one test.
pub fn temp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/store-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    mode(&dir, 0o700);
    dir
}

pub fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

pub fn open(dir: &Path) -> fs::File {
    fs::File::open(dir).unwrap()
}

/// A node that is not a file: `open` must neither follow nor wait.
pub fn node(path: &Path, kind: FileType) {
    let mode = Mode::from_raw_mode(0o600);
    mknodat(rustix::fs::CWD, path, kind, mode, 0).unwrap();
}

/// Puts something hostile at a path.
pub type Plant<'a> = &'a dyn Fn(&Path);

/// Starts this test binary again, in the test `child` of a module.
pub fn spawn(module: &str, vars: &[(&str, &str)]) -> Child {
    let test = format!("store::{module}::tests::child");
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--nocapture"])
        .envs(vars.iter().copied())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

pub fn finish(mut child: Child) {
    assert!(child.wait().unwrap().success());
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn put(dir: &Path, bytes: &[u8]) -> Result<()> {
    write(open(dir).as_fd(), "tags.toml", bytes)
}

#[test]
fn child() {
    let Ok(dir) = std::env::var("STORE_ATOMIC_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    if let Ok(fill) = std::env::var("STORE_ATOMIC_FILL") {
        let text = fill.repeat(200_000);
        for _ in 0..50 {
            put(&dir, text.as_bytes()).unwrap();
        }
        return;
    }
    let kill_at: u8 = std::env::var("STORE_ATOMIC_STEP").unwrap().parse().unwrap();
    let mut seen = String::new();
    write_with(open(&dir).as_fd(), "tags.toml", b"new content", |step| {
        seen += &step.to_string();
        fs::write(dir.join("steps"), &seen).unwrap();
        if step == kill_at {
            let me = rustix::process::getpid();
            rustix::process::kill_process(me, rustix::process::Signal::KILL).unwrap();
        }
    })
    .unwrap();
}

#[test]
fn writes_new_and_replaced_file() {
    let dir = temp("atomic-new");
    for text in [&b"one"[..], b"two\0\xff"] {
        put(&dir, text).unwrap();
        assert_eq!(fs::read(dir.join("tags.toml")).unwrap(), text);
        let meta = fs::metadata(dir.join("tags.toml")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        assert_eq!(names(&dir), ["tags.toml"]);
    }
    let (a, b) = (random().unwrap(), random().unwrap());
    assert!(a.len() == 32 && a.bytes().all(|c| b"0123456789abcdef".contains(&c)));
    assert_ne!(a, b);
}

#[test]
fn replaces_a_symlink_not_its_target() {
    let dir = temp("atomic-link");
    let outside = temp("atomic-link-outside").join("file");
    fs::write(&outside, "keep").unwrap();
    symlink(&outside, dir.join("tags.toml")).unwrap();
    put(&dir, b"new").unwrap();
    assert!(
        fs::symlink_metadata(dir.join("tags.toml"))
            .unwrap()
            .is_file()
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
}

#[test]
fn failure_leaves_no_temporary_file() {
    let dir = temp("atomic-folder");
    fs::create_dir(dir.join("tags.toml")).unwrap();
    fs::write(dir.join(".tags.x"), "foreign").unwrap();
    let error = put(&dir, b"new").unwrap_err();
    assert_eq!((error.code, error.kind), ("io_failed", Kind::Failed));
    assert!(error.args[0].1.ends_with("/tags.toml"));
    assert_eq!(names(&dir), [".tags.x", "tags.toml"]);
    assert!(dir.join("tags.toml").is_dir());
}

#[test]
fn a_crash_at_every_step_leaves_one_whole_file() {
    for step in 1..=5u8 {
        let dir = temp(&format!("atomic-crash-{step}"));
        put(&dir, b"old content").unwrap();
        let status = spawn(
            "atomic",
            &[
                ("STORE_ATOMIC_DIR", dir.to_str().unwrap()),
                ("STORE_ATOMIC_STEP", &step.to_string()),
            ],
        )
        .wait()
        .unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
        let want = if step <= 3 {
            "old content"
        } else {
            "new content"
        };
        assert_eq!(fs::read_to_string(dir.join("tags.toml")).unwrap(), want);
        let steps = fs::read_to_string(dir.join("steps")).unwrap();
        assert_eq!(steps, "12345"[..usize::from(step)]);
        put(&dir, b"next").unwrap();
        assert_eq!(fs::read(dir.join("tags.toml")).unwrap(), b"next");
    }
}

#[test]
fn two_writers_never_mix() {
    let dir = temp("atomic-two");
    let text = |fill: &str| fill.repeat(200_000);
    put(&dir, text("a").as_bytes()).unwrap();
    let mut writers = ["a", "b"].map(|fill| {
        spawn(
            "atomic",
            &[
                ("STORE_ATOMIC_DIR", dir.to_str().unwrap()),
                ("STORE_ATOMIC_FILL", fill),
            ],
        )
    });
    while writers.iter_mut().any(|w| w.try_wait().unwrap().is_none()) {
        let read = fs::read_to_string(dir.join("tags.toml")).unwrap();
        assert!(read == text("a") || read == text("b"), "{}", read.len());
    }
    let _ = writers.map(finish);
}
