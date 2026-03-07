use super::*;
use crate::store::atomic::tests::{finish, mode, open, spawn, temp};
use crate::store::{grants, tags};
use rustix::io::{FdFlags, fcntl_getfd};
use std::fs;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::symlink;
use std::process::Command;

const SHORT: Duration = Duration::from_millis(200);
/// Long enough to outlive another test's fork, far shorter than any holder here.
const SOON: Duration = Duration::from_secs(1);

#[test]
fn child() {
    let Ok(job) = std::env::var("STORE_LOCK_JOB") else {
        return;
    };
    let dir = PathBuf::from(std::env::var("STORE_LOCK_DIR").unwrap());
    let runtime = open(&dir.join("run"));
    match job.as_str() {
        "hold" => {
            let _lock = take(runtime.as_fd(), "lock", SOON).unwrap();
            fs::write(dir.join("held"), "").unwrap();
            thread::sleep(Duration::from_secs(60));
        }
        "tags" => {
            let root = open(&dir.join("root"));
            let who = std::env::var("STORE_LOCK_WHO").unwrap();
            for n in 0..25 {
                let _lock = lock(runtime.as_fd()).unwrap();
                let mut all = tags::load(root.as_fd()).unwrap();
                let mut entry = all.entries[0].clone();
                entry.id = crate::store::atomic::random().unwrap();
                entry.path = format!("{who}-{n}");
                all.entries.push(entry);
                tags::save(root.as_fd(), &all).unwrap();
            }
        }
        _ => {
            for _ in 0..25 {
                let _lock = lock(runtime.as_fd()).unwrap();
                grants::change_in(&dir.join("config"), |_| {}).unwrap();
            }
        }
    }
}

fn folder(name: &str) -> (PathBuf, fs::File) {
    let dir = temp(name);
    fs::create_dir(dir.join("run")).unwrap();
    let runtime = open(&dir.join("run"));
    (dir, runtime)
}

fn job(dir: &Path, job: &str, who: &str) -> std::process::Child {
    spawn(
        "lock",
        &[
            ("STORE_LOCK_JOB", job),
            ("STORE_LOCK_DIR", dir.to_str().unwrap()),
            ("STORE_LOCK_WHO", who),
        ],
    )
}

#[test]
fn runtime_folder() {
    let dir = temp("lock-runtime");
    let root = open(&temp("lock-runtime-root"));
    let refused = |base: Option<&Path>| {
        let error = runtime_in(base, root.as_fd()).unwrap_err();
        assert_eq!(
            (error.code, error.kind),
            ("no_runtime_dir", Kind::System),
            "{base:?}"
        );
    };
    fs::write(dir.join("file"), "").unwrap();
    for name in ["good", "open", "planted", "elsewhere"] {
        fs::create_dir(dir.join(name)).unwrap();
        mode(&dir.join(name), 0o700);
    }
    mode(&dir.join("open"), 0o750);
    symlink(dir.join("good"), dir.join("link")).unwrap();
    symlink(dir.join("elsewhere"), dir.join("planted/crcr")).unwrap();
    refused(None);
    refused(Some(Path::new("relative")));
    for name in ["none", "file", "link", "link/", "open", "planted"] {
        refused(Some(&dir.join(name)));
    }
    assert_eq!(fs::read_dir(dir.join("elsewhere")).unwrap().count(), 0);

    let good = dir.join("good");
    let made = runtime_in(Some(&good), root.as_fd()).unwrap();
    let out = Command::new("stat")
        .args(["-c", "%d %i"])
        .arg(temp_path(&root))
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let mut numbers = text.split_whitespace().map(|n| n.parse::<u64>().unwrap());
    let (dev, ino) = (numbers.next().unwrap(), numbers.next().unwrap());
    assert_eq!(made, good.join("crcr").join(format!("{dev:x}-{ino:x}")));
    for path in [&made, &good.join("crcr")] {
        let meta = fs::metadata(path).unwrap();
        assert_eq!(std::os::unix::fs::MetadataExt::mode(&meta) & 0o7777, 0o700);
    }
    assert_eq!(runtime_in(Some(&good), root.as_fd()).unwrap(), made);
}

fn temp_path(file: &fs::File) -> PathBuf {
    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap()
}

#[test]
fn busy_until_the_holder_is_killed() {
    let (dir, runtime) = folder("lock-busy");
    let mut holder = job(&dir, "hold", "");
    let start = Instant::now();
    while !dir.join("held").exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10));
    }
    let error = take(runtime.as_fd(), "lock", SHORT).unwrap_err();
    assert_eq!((error.code, error.kind), ("busy", Kind::Refused));
    holder.kill().unwrap();
    holder.wait().unwrap();
    take(runtime.as_fd(), "lock", SOON).unwrap();
}

#[test]
fn locks_are_not_inherited() {
    let (_dir, runtime) = folder("lock-cloexec");
    let fd = runtime.as_fd();
    let held = [
        lock(fd).unwrap(),
        running(fd, Hold::Shared).unwrap().unwrap(),
        take(fd, ".lock", SHORT).unwrap(),
    ];
    for lock in &held {
        assert!(fcntl_getfd(&lock.file).unwrap().contains(FdFlags::CLOEXEC));
    }
    let mut sleeper = Command::new("sleep").arg("30").spawn().unwrap();
    drop(held);
    take(fd, "lock", SOON).unwrap();
    take(fd, "running", SOON).unwrap();
    take(fd, ".lock", SOON).unwrap();
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
}

#[test]
fn only_the_last_copy_releases() {
    let (_dir, runtime) = folder("lock-copy");
    let first = lock(runtime.as_fd()).unwrap();
    let second = first.file.try_clone().unwrap();
    drop(first);
    let error = take(runtime.as_fd(), "lock", SHORT).unwrap_err();
    assert_eq!(error.code, "busy");
    drop(second);
    take(runtime.as_fd(), "lock", SOON).unwrap();
}

#[test]
fn running_shared_and_exclusive() {
    let (_dir, runtime) = folder("lock-running");
    let fd = runtime.as_fd();
    let one = running(fd, Hold::Shared).unwrap().unwrap();
    let two = running(fd, Hold::Shared).unwrap().unwrap();
    assert!(running(fd, Hold::Exclusive).unwrap().is_none());
    drop((one, two));
    let _all = take(fd, "running", SOON).unwrap();
    assert!(running(fd, Hold::Shared).unwrap().is_none());
}

#[test]
fn two_processes_save_without_loss() {
    let (dir, _runtime) = folder("lock-tags");
    fs::create_dir_all(dir.join("root/.crcr")).unwrap();
    mode(&dir.join("root/.crcr"), 0o700);
    let first = tags::Tags {
        schema: 1,
        tags: Default::default(),
        entries: vec![tags::Entry {
            id: "0".repeat(32),
            path: ".".into(),
            ino: "1".into(),
            btime: "1.000000000".into(),
            fsid: String::new(),
            tags: vec![],
            engine_windows: None,
        }],
    };
    let root = open(&dir.join("root"));
    tags::save(root.as_fd(), &first).unwrap();
    let _ = ["a", "b"].map(|who| job(&dir, "tags", who)).map(finish);
    let all = tags::load(root.as_fd()).unwrap();
    assert_eq!(all.entries.len(), 51);
    assert_eq!(all.entries[0].path, ".");
}

#[test]
fn lock_order_does_not_deadlock() {
    let (dir, _runtime) = folder("lock-order");
    let start = Instant::now();
    let _ = ["a", "b"].map(|who| job(&dir, "order", who)).map(finish);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_planted_symlink_is_not_followed() {
    let (dir, runtime) = folder("lock-planted");
    symlink(dir.join("target"), dir.join("run/lock")).unwrap();
    let error = lock(runtime.as_fd()).unwrap_err();
    assert_eq!(error.code, "io_failed");
    assert!(!dir.join("target").exists());
}
