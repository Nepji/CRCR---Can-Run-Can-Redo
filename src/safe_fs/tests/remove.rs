use super::*;
use rustix::fs::{CWD, FileType, Mode, OFlags, fstat, mkdirat, mknodat, openat};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn remove(tmp: &Tmp, name: impl AsRef<OsStr>) -> Result<()> {
    remove_tree(tmp.boxed().as_fd(), name.as_ref())
}

fn file(path: PathBuf) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "x").unwrap();
}

#[test]
fn files_and_folders() {
    let tmp = Tmp::new("remove-plain");
    file(tmp.at("box/neighbour/a"));
    file(tmp.at("box/file"));
    fs::create_dir(tmp.at("box/empty")).unwrap();
    file(tmp.at("box/tree/a/b/c"));
    file(tmp.at("box/tree/a/d"));
    for name in [&b"byte\xff"[..], b"line\nbreak", b"-rf"] {
        file(tmp.at("box/tree").join(os(name)).join(os(name)));
        file(tmp.at("box").join(os(name)));
        remove(&tmp, os(name)).unwrap();
    }
    for name in ["file", "empty", "tree"] {
        remove(&tmp, name).unwrap();
    }
    assert_eq!(names(&tmp.at("box")), ["neighbour"]);
    assert_eq!(names(&tmp.at("box/neighbour")), ["a"]);
    tmp.done();
}

#[test]
fn links_are_not_entered() {
    let tmp = Tmp::new("remove-links");
    file(tmp.at("box/neighbour"));
    fs::create_dir(tmp.at("box/tree")).unwrap();
    let targets = [
        tmp.at("outside"),
        tmp.at("outside/keep"),
        "..".into(),
        "nothing".into(),
    ];
    for (i, target) in targets.iter().enumerate() {
        symlink(target, tmp.at(format!("box/tree/{i}"))).unwrap();
        symlink(target, tmp.at(format!("box/{i}"))).unwrap();
    }
    remove(&tmp, "tree").unwrap();
    for i in 0..targets.len() {
        remove(&tmp, i.to_string()).unwrap();
    }
    assert_eq!(names(&tmp.at("box")), ["neighbour"]);
    assert_eq!(names(&tmp.at("outside")), ["keep"]);
    tmp.done();
}

/// Removes the names in a thread; fails if that takes more than a second.
fn remove_in_time(tmp: &Tmp, names: &'static [&str]) {
    let (send, receive) = std::sync::mpsc::channel();
    let dir = tmp.boxed();
    std::thread::spawn(move || {
        for name in names {
            remove_tree(dir.as_fd(), OsStr::new(name)).unwrap();
        }
        send.send(()).unwrap();
    });
    receive.recv_timeout(Duration::from_secs(1)).unwrap();
}

#[test]
fn fifo() {
    let tmp = Tmp::new("remove-fifo");
    fs::create_dir(tmp.at("box/tree")).unwrap();
    for name in ["box/tree/fifo", "box/tree/fifo-open", "box/fifo"] {
        mknodat(CWD, tmp.at(name), FileType::Fifo, Mode::RWXU, 0).unwrap();
    }
    // Read and write at once: opens without a second side.
    let _both = File::options()
        .read(true)
        .write(true)
        .open(tmp.at("box/tree/fifo-open"))
        .unwrap();
    remove_in_time(&tmp, &["tree", "fifo"]);
    assert!(names(&tmp.at("box")).is_empty());
    tmp.done();
}

#[test]
fn socket() {
    let tmp = Tmp::new("remove-socket");
    fs::create_dir(tmp.at("box/tree")).unwrap();
    for name in ["box/tree/socket", "box/socket"] {
        mknodat(CWD, tmp.at(name), FileType::Socket, Mode::RWXU, 0).unwrap();
    }
    remove_in_time(&tmp, &["tree", "socket"]);
    assert!(names(&tmp.at("box")).is_empty());
    tmp.done();
}

#[test]
fn hard_link_loses_only_its_name() {
    let tmp = Tmp::new("remove-hard");
    fs::create_dir(tmp.at("box/tree")).unwrap();
    fs::hard_link(tmp.at("outside/keep"), tmp.at("box/tree/hard")).unwrap();
    let ino = fs::metadata(tmp.at("outside/keep")).unwrap().ino();
    remove(&tmp, "tree").unwrap();
    let after = fs::metadata(tmp.at("outside/keep")).unwrap();
    assert_eq!((after.ino(), after.nlink()), (ino, 1));
    tmp.done();
}

/// Descriptors of this process that point below `root`; parallel tests do not count.
fn descriptors(root: &Path) -> usize {
    let entries = fs::read_dir("/proc/self/fd").unwrap();
    entries
        .filter(
            |entry| match fs::read_link(entry.as_ref().unwrap().path()) {
                Ok(target) => target.starts_with(root),
                // The deep folders have paths that are too long to read.
                Err(error) => error.raw_os_error() == Some(libc::ENAMETOOLONG),
            },
        )
        .count()
}

#[test]
fn deep_tree() {
    let tmp = Tmp::new("remove-deep");
    let dir = tmp.boxed();
    let mut at = File::open(tmp.at("box")).unwrap();
    for level in 0..20_000 {
        let name = if level == 0 { "tree" } else { "d" };
        mkdirat(&at, name, Mode::RWXU).unwrap();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        at = openat(&at, name, flags, Mode::empty()).unwrap().into();
    }
    drop(at);
    let before = descriptors(&tmp.0);
    let done = AtomicBool::new(false);
    let (most, samples) = std::thread::scope(|scope| {
        let counter = scope.spawn(|| {
            let (mut most, mut samples) = (0, 0);
            while !done.load(Ordering::Relaxed) {
                most = most.max(descriptors(&tmp.0));
                samples += 1;
            }
            (most, samples)
        });
        let worker = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn_scoped(scope, || remove_tree(dir.as_fd(), OsStr::new("tree")))
            .unwrap();
        let result = worker.join();
        done.store(true, Ordering::Relaxed);
        result.unwrap().unwrap();
        counter.join().unwrap()
    });
    println!("descriptors before {before}, most {most}, samples {samples}");
    assert!(most > before && most <= before + 10);
    assert!(names(&tmp.at("box")).is_empty());
    tmp.done();
}

#[test]
fn wide_folder() {
    let tmp = Tmp::new("remove-wide");
    fs::create_dir(tmp.at("box/tree")).unwrap();
    for i in 0..20_000 {
        File::create(tmp.at(format!("box/tree/{i}"))).unwrap();
    }
    remove(&tmp, "tree").unwrap();
    assert!(names(&tmp.at("box")).is_empty());
    tmp.done();
}

#[test]
fn folders_without_rights() {
    let tmp = Tmp::new("remove-rights");
    file(tmp.at("box/tree/a/b/c/d"));
    file(tmp.at("box/tree/a/b/locked"));
    fs::hard_link(tmp.at("box/tree/a/b/locked"), tmp.at("outside/locked")).unwrap();
    mode(&tmp.at("outside/locked"), 0);
    mode(&tmp.at("box/tree/a/b/c"), 0o300);
    mode(&tmp.at("box/tree/a/b"), 0o500);
    mode(&tmp.at("box/tree/a"), 0);
    mode(&tmp.at("box/tree"), 0);
    remove(&tmp, "tree").unwrap();
    assert!(names(&tmp.at("box")).is_empty());
    assert_eq!(mode_of(&tmp.at("outside/locked")), 0);
    tmp.done();
}

#[test]
fn missing_and_bad_names() {
    let tmp = Tmp::new("remove-names");
    file(tmp.at("box/a/b"));
    remove(&tmp, "missing").unwrap();
    for name in ["", ".", "..", "a/b", "../outside"] {
        let error = remove(&tmp, name).unwrap_err();
        assert_eq!((error.kind, error.code), (Kind::Failed, "io_failed"));
        assert_eq!(error.args[1], ("reason", "not a plain name".into()));
    }
    assert_eq!(names(&tmp.at("box/a")), ["b"]);
    tmp.done();
}

#[test]
fn moved_folder_stops() {
    let tmp = Tmp::new("remove-moved");
    fs::create_dir_all(tmp.at("box/parent/child")).unwrap();
    let parent = fstat(File::open(tmp.at("box/parent")).unwrap()).unwrap();
    let child = File::open(tmp.at("box/parent/child")).unwrap();
    let expected = (parent.st_dev, parent.st_ino);
    up(child.as_fd(), expected).unwrap();
    fs::rename(tmp.at("box/parent/child"), tmp.at("outside/child")).unwrap();
    let error = up(child.as_fd(), expected).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the folder was moved while it was deleted"
    );
    assert_eq!(names(&tmp.at("outside")), ["child", "keep"]);
    tmp.done();
}

/// Deletes a leftover of a racing round; a link is removed, not followed.
fn clear(tmp: &Tmp, name: &str) {
    let path = tmp.at("box").join(name);
    assert!(path.starts_with(base()));
    match fs::symlink_metadata(&path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path).unwrap(),
        Ok(_) => fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

/// Runs `remove_tree` while `attack` runs without pause; true if an attack step succeeded meanwhile.
fn race(tmp: &Tmp, attack: impl Fn() -> bool + Sync) -> bool {
    let (stop, hits, tries) = (
        AtomicBool::new(false),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                if attack() {
                    hits.fetch_add(1, Ordering::SeqCst);
                }
                tries.fetch_add(1, Ordering::SeqCst);
            }
        });
        let start = Instant::now();
        while tries.load(Ordering::SeqCst) == 0 && start.elapsed() < Duration::from_secs(5) {
            std::hint::spin_loop();
        }
        let before = hits.load(Ordering::SeqCst);
        // Both results are allowed.
        let _ = remove(tmp, "tree");
        let during = hits.load(Ordering::SeqCst) > before;
        stop.store(true, Ordering::SeqCst);
        during
    })
}

#[test]
fn racing_link_swap() {
    let tmp = Tmp::new("remove-swap");
    file(tmp.at("outside/x"));
    file(tmp.at("outside/y/z"));
    let mut raced = 0;
    for _ in 0..300 {
        file(tmp.at("box/tree/sub/x"));
        file(tmp.at("box/tree/sub/y/z"));
        symlink(tmp.at("outside"), tmp.at("box/link")).unwrap();
        let (a, b) = (tmp.at("box/tree/sub"), tmp.at("box/link"));
        raced += usize::from(race(&tmp, || exchange(&a, &b)));
        tmp.intact();
        assert_eq!(names(&tmp.at("outside")), ["keep", "x", "y"]);
        assert_eq!(names(&tmp.at("outside/y")), ["z"]);
        clear(&tmp, "tree");
        clear(&tmp, "link");
    }
    println!("rounds with an exchange during remove_tree: {raced} of 300");
    assert!(raced >= 30, "no race: {raced}");
    tmp.done();
}

#[test]
fn racing_folder_move() {
    let tmp = Tmp::new("remove-move");
    file(tmp.at("box/x"));
    file(tmp.at("box/y/z"));
    let mut raced = 0;
    for _ in 0..300 {
        for i in 0..20 {
            file(tmp.at(format!("box/tree/a/b/{i}")));
        }
        let (a, b) = (tmp.at("box/tree/a/b"), tmp.at("box/moved"));
        raced += usize::from(race(&tmp, || {
            let out = fs::rename(&a, &b).is_ok();
            let back = fs::rename(&b, &a).is_ok();
            out || back
        }));
        tmp.intact();
        assert_eq!(fs::read(tmp.at("box/x")).unwrap(), b"x");
        assert_eq!(fs::read(tmp.at("box/y/z")).unwrap(), b"x");
        clear(&tmp, "tree");
        clear(&tmp, "moved");
    }
    println!("rounds with a move during remove_tree: {raced} of 300");
    assert!(raced >= 30, "no race: {raced}");
    tmp.done();
}

#[test]
#[ignore = "needs user namespaces"]
fn mount_inside() {
    const CHILD: &str = "CRCR_MOUNT_TEST";
    if let Some(root) = std::env::var_os(CHILD) {
        let tmp = Tmp(root.into());
        assert!(tmp.0.starts_with(base()));
        let mounted = Command::new("mount")
            .args(["-t", "tmpfs", "tmpfs"])
            .arg(tmp.at("box/tree/m"))
            .status()
            .unwrap();
        assert!(mounted.success());
        fs::write(tmp.at("box/tree/m/keep"), "mounted").unwrap();
        let error = remove(&tmp, "tree").unwrap_err();
        assert_eq!(error.code, "io_failed");
        assert_eq!(error.args[1].1, "another file system is mounted here");
        assert_eq!(fs::read(tmp.at("box/tree/m/keep")).unwrap(), b"mounted");
        return;
    }
    let tmp = Tmp::new("remove-mount");
    fs::create_dir_all(tmp.at("box/tree/m")).unwrap();
    let out = Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "safe_fs::tests::remove::mount_inside"])
        .args(["--ignored", "--nocapture"])
        .env(CHILD, &tmp.0)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    println!("{text}{errors}");
    assert!(out.status.success() && text.contains("1 passed"));
    tmp.done();
}
